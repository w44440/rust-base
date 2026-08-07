use std::env;

use anyhow::Context;

use crate::{deepseek::DeepSeekConfig, storage::S3Config};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub host: String,
    pub port: u16,
    pub database_url: String,
    pub logto_issuer: String,
    pub logto_jwks_uri: String,
    pub logto_audience: String,
    pub otel_enabled: bool,
    pub log_level: String,
    pub s3: S3Config,
    pub deepseek: DeepSeekConfig,
}

impl Config {
    pub fn from_env() -> anyhow::Result<Self> {
        let logto_issuer = required("LOGTO_ISSUER")?;
        let logto_jwks_uri = env::var("LOGTO_JWKS_URI")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| format!("{logto_issuer}/jwks"));
        let port = env::var("PORT")
            .unwrap_or_else(|_| "3003".to_string())
            .parse()
            .context("PORT 必须是有效端口号")?;

        Ok(Self {
            host: env::var("HOST").unwrap_or_else(|_| "0.0.0.0".to_string()),
            port,
            database_url: required("DATABASE_URL")?,
            logto_issuer,
            logto_jwks_uri,
            logto_audience: required("LOGTO_AUDIENCE")?,
            otel_enabled: [
                "OTEL_EXPORTER_OTLP_ENDPOINT",
                "OTEL_EXPORTER_OTLP_TRACES_ENDPOINT",
                "OTEL_EXPORTER_OTLP_LOGS_ENDPOINT",
            ]
            .iter()
            .any(|key| env::var(key).is_ok_and(|value| !value.trim().is_empty())),
            log_level: env::var("RUST_LOG").unwrap_or_else(|_| "info".to_string()),
            s3: S3Config {
                endpoint: required("S3_ENDPOINT")?,
                bucket: required("S3_BUCKET")?,
                access_key: required("S3_ACCESS_KEY")?,
                secret_key: required("S3_SECRET_KEY")?,
                region: env::var("S3_REGION").unwrap_or_else(|_| "us-east-1".to_string()),
            },
            deepseek: DeepSeekConfig {
                endpoint: required("DEEPSEEK_ENDPOINT")?,
                model: required("DEEPSEEK_MODEL")?,
                api_key: required("DEEPSEEK_API_KEY")?,
            },
        })
    }
}

fn required(key: &'static str) -> anyhow::Result<String> {
    env::var(key)
        .ok()
        .filter(|value| !value.trim().is_empty())
        .with_context(|| format!("缺少必填环境变量 {key}"))
}
