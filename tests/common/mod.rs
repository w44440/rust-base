use std::sync::Arc;

use async_trait::async_trait;
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use qc_backend::auth::{KeyProvider, TokenValidator};
use rsa::{
    RsaPrivateKey, RsaPublicKey,
    pkcs1::{EncodeRsaPrivateKey, LineEnding},
    rand_core::OsRng,
    traits::PublicKeyParts,
};

/// 一把 RSA 公钥的 JWK 形态（kid + n/e），签发方与内存 JWKS 共用。
#[derive(Clone)]
pub struct PublicJwk {
    pub kid: String,
    pub n: String,
    pub e: String,
}

pub struct TestKey {
    pub private_pem: String,
    pub public: PublicJwk,
}

impl TestKey {
    pub fn generate() -> Self {
        let private = RsaPrivateKey::new(&mut OsRng, 2048).expect("生成测试 RSA 密钥失败");
        let public = RsaPublicKey::from(&private);
        let private_pem = private
            .to_pkcs1_pem(LineEnding::LF)
            .expect("编码私钥失败")
            .to_string();
        let n = b64u(&public.n().to_bytes_be());
        let e = b64u(&public.e().to_bytes_be());
        Self {
            private_pem,
            public: PublicJwk {
                kid: "test-key-1".to_string(),
                n,
                e,
            },
        }
    }
}

/// 用内存 JWKS 构造验证器，避免测试走网络。
pub fn jwks_provider(key: &TestKey, issuer: &str, audience: &str) -> TokenValidator {
    struct MemoryJwks {
        jwk: PublicJwk,
    }

    #[async_trait]
    impl KeyProvider for MemoryJwks {
        async fn decoding_key(
            &self,
            kid: &str,
        ) -> anyhow::Result<Option<jsonwebtoken::DecodingKey>> {
            if kid != self.jwk.kid {
                return Ok(None);
            }
            let key = jsonwebtoken::DecodingKey::from_rsa_components(&self.jwk.n, &self.jwk.e)?;
            Ok(Some(key))
        }
    }

    TokenValidator::new(
        Arc::new(MemoryJwks {
            jwk: key.public.clone(),
        }),
        issuer,
        audience,
    )
}

pub struct TestToken {
    private_pem: String,
    header: Header,
    claims: serde_json::Value,
}

impl TestToken {
    pub fn new(private_pem: &str, claims: serde_json::Value) -> Self {
        let mut header = Header::new(Algorithm::RS256);
        header.kid = Some("test-key-1".to_string());
        Self {
            private_pem: private_pem.to_string(),
            header,
            claims,
        }
    }

    pub fn encode(&self) -> String {
        let key = EncodingKey::from_rsa_pem(self.private_pem.as_bytes()).expect("解析私钥失败");
        jsonwebtoken::encode(&self.header, &self.claims, &key).expect("签发测试 token 失败")
    }
}

pub fn now_ts() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

/// RFC 4648 base64url（无填充）。
fn b64u(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        if chunk.len() > 1 {
            out.push(ALPHABET[(n >> 6) as usize & 63] as char);
        }
        if chunk.len() > 2 {
            out.push(ALPHABET[n as usize & 63] as char);
        }
    }
    out
}
