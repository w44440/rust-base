// 集成测试辅助库：不同测试文件只使用其中一部分，整体放行死代码告警。
#![allow(dead_code)]

use std::sync::Arc;

use async_trait::async_trait;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use qc_backend::auth::{KeyProvider, TokenValidator};
use qc_backend::db::Pinger;
use qc_backend::jobs::InMemoryJobQueue;
use qc_backend::repo::Repo;
use qc_backend::storage::InMemoryStore;
use rsa::{
    RsaPrivateKey, RsaPublicKey,
    pkcs1::{EncodeRsaPrivateKey, LineEnding},
    rand_core::OsRng,
    traits::PublicKeyParts,
};
use tower::ServiceExt;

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

pub struct OkPinger;
#[async_trait]
impl Pinger for OkPinger {
    async fn ping(&self) -> anyhow::Result<()> {
        Ok(())
    }
}

pub struct DownPinger;
#[async_trait]
impl Pinger for DownPinger {
    async fn ping(&self) -> anyhow::Result<()> {
        Err(anyhow::anyhow!("数据库不可用"))
    }
}

const ISSUER: &str = "https://auth.example.com/oidc";
const AUDIENCE: &str = "qc-api";

/// 用内存 repo 与内存对象存储构建完整应用，返回 router、签发 token 用的密钥和存储句柄。
pub fn test_app(repo: Arc<dyn Repo>) -> (axum::Router, TestKey, Arc<InMemoryStore>) {
    let key = TestKey::generate();
    let validator = jwks_provider(&key, ISSUER, AUDIENCE);
    let storage = Arc::new(InMemoryStore::default());
    let router = qc_backend::build_router(qc_backend::AppState {
        pinger: Arc::new(OkPinger),
        auth: Arc::new(validator),
        repo,
        storage: storage.clone(),
        presign_ttl: std::time::Duration::from_secs(300),
        jobs: Arc::new(InMemoryJobQueue::default()),
    });
    (router, key, storage)
}

pub fn token(key: &TestKey, overrides: &[(&str, serde_json::Value)]) -> String {
    let mut claims = serde_json::json!({
        "sub": "user-42",
        "username": "zhang-san",
        "name": "张三",
        "iss": ISSUER,
        "aud": AUDIENCE,
        "exp": now_ts() + 3600,
    });
    for (k, v) in overrides {
        claims[k] = v.clone();
    }
    let payload = TestToken::new(&key.private_pem, claims);
    payload.encode()
}

/// 发起带可选认证头的请求，返回状态码与 JSON 响应体。
pub async fn send_json(
    router: axum::Router,
    method: &str,
    path: &str,
    auth_header: Option<String>,
    body: Option<serde_json::Value>,
) -> (StatusCode, serde_json::Value) {
    let mut builder = Request::builder().uri(path).method(method);
    if let Some(h) = auth_header {
        builder = builder.header(header::AUTHORIZATION, h);
    }
    let body = body
        .map(|b| serde_json::to_vec(&b).unwrap())
        .unwrap_or_default();
    if !body.is_empty() {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
    }
    let request = builder.body(Body::from(body)).unwrap();
    let resp = router.oneshot(request).await.unwrap();
    let status = resp.status();
    let resp_body = resp.into_body().collect().await.unwrap().to_bytes();
    let value = serde_json::from_slice(&resp_body).unwrap_or(serde_json::Value::Null);
    (status, value)
}

/// 发起 multipart 文件上传请求，返回状态码与 JSON 响应体。
pub async fn send_upload(
    router: axum::Router,
    path: &str,
    auth_header: Option<String>,
    filename: &str,
    content: &[u8],
) -> (StatusCode, serde_json::Value) {
    let boundary = "qc-test-boundary";
    let mut body = Vec::new();
    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(
        format!("Content-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\n")
            .as_bytes(),
    );
    body.extend_from_slice(
        b"Content-Type: application/vnd.openxmlformats-officedocument.spreadsheetml.sheet\r\n\r\n",
    );
    body.extend_from_slice(content);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

    let mut builder = Request::builder()
        .uri(path)
        .method("POST")
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .header(header::CONTENT_LENGTH, body.len());
    if let Some(h) = auth_header {
        builder = builder.header(header::AUTHORIZATION, h);
    }
    let request = builder.body(Body::from(body)).unwrap();
    let resp = router.oneshot(request).await.unwrap();
    let status = resp.status();
    let resp_body = resp.into_body().collect().await.unwrap().to_bytes();
    let value = serde_json::from_slice(&resp_body).unwrap_or(serde_json::Value::Null);
    (status, value)
}

/// 发起原始请求（用于下载等非 JSON 响应），返回状态码、Content-Type 与字节。
pub async fn send_raw(
    router: axum::Router,
    method: &str,
    path: &str,
    auth_header: Option<String>,
) -> (StatusCode, Option<String>, Vec<u8>) {
    let mut builder = Request::builder().uri(path).method(method);
    if let Some(h) = auth_header {
        builder = builder.header(header::AUTHORIZATION, h);
    }
    let request = builder.body(Body::empty()).unwrap();
    let resp = router.oneshot(request).await.unwrap();
    let status = resp.status();
    let content_type = resp
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    (status, content_type, body.to_vec())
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
