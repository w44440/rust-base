#![allow(dead_code)]

use std::sync::Arc;

use async_trait::async_trait;
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use {{crate_name}}::auth::{KeyProvider, TokenValidator};
use rsa::{
    RsaPrivateKey, RsaPublicKey,
    pkcs1::{EncodeRsaPrivateKey, LineEnding},
    rand_core::OsRng,
    traits::PublicKeyParts,
};

pub const TEST_AUDIENCE: &str = "test-api";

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
        Self {
            private_pem: private
                .to_pkcs1_pem(LineEnding::LF)
                .expect("编码私钥失败")
                .to_string(),
            public: PublicJwk {
                kid: "test-key-1".to_string(),
                n: b64u(&public.n().to_bytes_be()),
                e: b64u(&public.e().to_bytes_be()),
            },
        }
    }
}

pub fn jwks_provider(key: &TestKey, issuer: &str, audience: &str) -> TokenValidator {
    struct MemoryJwks(PublicJwk);

    #[async_trait]
    impl KeyProvider for MemoryJwks {
        async fn decoding_key(
            &self,
            kid: &str,
        ) -> anyhow::Result<Option<jsonwebtoken::DecodingKey>> {
            if kid != self.0.kid {
                return Ok(None);
            }
            Ok(Some(jsonwebtoken::DecodingKey::from_rsa_components(
                &self.0.n, &self.0.e,
            )?))
        }
    }

    TokenValidator::new(Arc::new(MemoryJwks(key.public.clone())), issuer, audience)
}

pub fn token(key: &TestKey, overrides: &[(&str, serde_json::Value)]) -> String {
    let mut claims = serde_json::json!({
        "sub": "user-42",
        "username": "zhang-san",
        "name": "张三",
        "iss": "https://auth.example.com/oidc",
        "aud": TEST_AUDIENCE,
        "exp": now_ts() + 3600,
    });
    for (key, value) in overrides {
        claims[*key] = value.clone();
    }
    let mut header = Header::new(Algorithm::RS256);
    header.kid = Some("test-key-1".to_string());
    jsonwebtoken::encode(
        &header,
        &claims,
        &EncodingKey::from_rsa_pem(key.private_pem.as_bytes()).expect("解析测试私钥失败"),
    )
    .expect("签发测试 token 失败")
}

pub fn now_ts() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

fn b64u(bytes: &[u8]) -> String {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    URL_SAFE_NO_PAD.encode(bytes)
}
