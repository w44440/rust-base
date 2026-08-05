use std::{
    collections::HashMap,
    sync::{Arc, RwLock},
    time::{Duration, Instant},
};

use anyhow::Context;
use async_trait::async_trait;
use axum::{
    Json,
    extract::{Request, State},
    http::{
        HeaderMap, StatusCode,
        header::{AUTHORIZATION, WWW_AUTHENTICATE},
    },
    middleware::Next,
    response::{IntoResponse, Response},
};
use jsonwebtoken::{DecodingKey, Validation, decode, decode_header};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::AppState;

const JWKS_CACHE_TTL: Duration = Duration::from_secs(3600);

/// 提供解码密钥的抽象，便于测试注入内存 JWKS。
#[async_trait]
pub trait KeyProvider: Send + Sync {
    async fn decoding_key(&self, kid: &str) -> anyhow::Result<Option<DecodingKey>>;
}

/// 从 Logto 的 JWKS 端点拉取密钥并缓存。
pub struct RemoteJwks {
    http: reqwest::Client,
    jwks_uri: String,
    cache: RwLock<Option<JwksCache>>,
}

/// 带拉取时间戳的密钥缓存，过期后由调用方触发刷新。
struct JwksCache {
    fetched_at: Instant,
    keys: HashMap<String, DecodingKey>,
}

impl JwksCache {
    fn is_fresh(&self) -> bool {
        self.fetched_at.elapsed() < JWKS_CACHE_TTL
    }

    fn get(&self, kid: &str) -> Option<DecodingKey> {
        self.keys.get(kid).cloned()
    }
}

impl RemoteJwks {
    pub fn new(jwks_uri: impl Into<String>) -> Self {
        Self {
            http: reqwest::Client::new(),
            jwks_uri: jwks_uri.into(),
            cache: RwLock::new(None),
        }
    }

    async fn fetch(&self) -> anyhow::Result<HashMap<String, DecodingKey>> {
        let body: JwksDocument = self
            .http
            .get(&self.jwks_uri)
            .send()
            .await
            .context("请求 JWKS 失败")?
            .error_for_status()
            .context("JWKS 端点返回错误状态")?
            .json()
            .await
            .context("解析 JWKS JSON 失败")?;

        let mut keys = HashMap::new();
        for jwk in body.keys {
            let (Some(kid), Some(kty)) = (jwk.kid, jwk.kty.as_deref()) else {
                continue;
            };
            if kty != "RSA" {
                tracing::warn!(kty, "跳过非 RSA 的 JWK");
                continue;
            }
            let (Some(n), Some(e)) = (jwk.n, jwk.e) else {
                continue;
            };
            let key = DecodingKey::from_rsa_components(&n, &e)
                .with_context(|| format!("解析 JWK {kid} 失败"))?;
            keys.insert(kid, key);
        }
        Ok(keys)
    }
}

#[async_trait]
impl KeyProvider for RemoteJwks {
    async fn decoding_key(&self, kid: &str) -> anyhow::Result<Option<DecodingKey>> {
        let cached = {
            let guard = self.cache.read().expect("cache poisoned");
            guard.as_ref().and_then(|c| {
                if c.is_fresh() {
                    c.get(kid).map(Some)
                } else {
                    None
                }
            })
        };
        if let Some(key) = cached {
            return Ok(key);
        }

        // 缓存缺失、已过期，或 kid 未命中（Logto 可能轮换了密钥）：重新拉取一次
        let keys = self.fetch().await?;
        let mut guard = self.cache.write().expect("cache poisoned");
        *guard = Some(JwksCache {
            fetched_at: Instant::now(),
            keys,
        });
        Ok(guard.as_ref().expect("刚写入缓存").get(kid))
    }
}

#[derive(Deserialize)]
struct JwksDocument {
    keys: Vec<Jwk>,
}

#[derive(Deserialize)]
struct Jwk {
    kid: Option<String>,
    kty: Option<String>,
    n: Option<String>,
    e: Option<String>,
}

/// JWT 载荷中我们关心的声明。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Claims {
    pub sub: String,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
}

/// 校验 Logto 签发的 JWT（issuer / audience / 签名 / 有效期）。
pub struct TokenValidator {
    provider: Arc<dyn KeyProvider>,
    validation: Validation,
    enabled: bool,
}

impl TokenValidator {
    pub fn new(
        provider: Arc<dyn KeyProvider>,
        issuer: impl Into<String>,
        audience: impl Into<String>,
    ) -> Self {
        let issuer = issuer.into();
        let audience = audience.into();
        let enabled = !issuer.is_empty() && !audience.is_empty();
        let mut validation = Validation::new(jsonwebtoken::Algorithm::RS256);
        if !issuer.is_empty() {
            validation.set_issuer(&[issuer]);
        }
        if !audience.is_empty() {
            validation.set_audience(&[audience]);
        }
        Self {
            provider,
            validation,
            enabled,
        }
    }

    pub async fn verify(&self, token: &str) -> anyhow::Result<Claims> {
        anyhow::ensure!(self.enabled, "认证未配置");
        let header = decode_header(token).context("解析 JWT 头失败")?;
        let kid = header.kid.context("JWT 缺少 kid")?;
        let key = self
            .provider
            .decoding_key(&kid)
            .await
            .with_context(|| format!("获取密钥 {kid} 失败"))?
            .with_context(|| format!("未知的密钥标识 {kid}"))?;
        let data = decode::<Claims>(token, &key, &self.validation).context("JWT 校验失败")?;
        Ok(data.claims)
    }
}

/// 已认证用户，作为受保护 handler 的提取器使用。
#[derive(Debug, Clone)]
pub struct AuthUser {
    pub sub: String,
    pub username: Option<String>,
    pub name: Option<String>,
}

impl From<Claims> for AuthUser {
    fn from(c: Claims) -> Self {
        Self {
            sub: c.sub,
            username: c.username,
            name: c.name,
        }
    }
}

impl AuthUser {
    pub fn display_name(&self) -> &str {
        self.name
            .as_deref()
            .or(self.username.as_deref())
            .unwrap_or(&self.sub)
    }

    /// 从请求头提取 Bearer token 并完成校验。
    async fn from_headers(state: &AppState, headers: &HeaderMap) -> Result<Self, AuthRejection> {
        let header = headers
            .get(AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| AuthRejection::new("missing_token", "缺少 Authorization 头"))?;

        let token = header
            .strip_prefix("Bearer ")
            .ok_or_else(|| AuthRejection::new("invalid_scheme", "认证方案必须是 Bearer"))?;

        let claims = state
            .auth
            .verify(token)
            .await
            .map_err(|e| AuthRejection::new("invalid_token", e.to_string()))?;

        Ok(claims.into())
    }
}

/// `/api/v1` 整层的路由中间件：校验通过后把 `AuthUser` 放入请求扩展，
/// handler 用 `Extension<AuthUser>` 获取，新增路由自动受保护。
pub async fn require_auth(
    State(state): State<AppState>,
    mut req: Request,
    next: Next,
) -> Result<Response, AuthRejection> {
    let user = AuthUser::from_headers(&state, req.headers()).await?;
    req.extensions_mut().insert(user);
    Ok(next.run(req).await)
}

pub struct AuthRejection {
    reason: &'static str,
    detail: String,
}

impl AuthRejection {
    fn new(reason: &'static str, detail: impl Into<String>) -> Self {
        Self {
            reason,
            detail: detail.into(),
        }
    }
}

impl IntoResponse for AuthRejection {
    fn into_response(self) -> Response {
        (
            StatusCode::UNAUTHORIZED,
            [(WWW_AUTHENTICATE, "Bearer")],
            Json(json!({
                "error": self.reason,
                "message": self.detail,
            })),
        )
            .into_response()
    }
}
