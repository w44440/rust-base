use std::env;

/// 所有可配置的环境变量键，测试清理与解析共用同一清单。
pub const CONFIG_KEYS: &[&str] = &[
    "HOST",
    "PORT",
    "DATABASE_URL",
    "LOGTO_ISSUER",
    "LOGTO_JWKS_URI",
    "LOGTO_AUDIENCE",
    "OTEL_EXPORTER_OTLP_ENDPOINT",
    "OTEL_EXPORTER_OTLP_TRACES_ENDPOINT",
    "OTEL_EXPORTER_OTLP_LOGS_ENDPOINT",
    "OTEL_EXPORTER_OTLP_HEADERS",
    "OTEL_SERVICE_NAME",
    "OTEL_RESOURCE_ATTRIBUTES",
    "RUST_LOG",
    "RUSTFS_ENDPOINT",
    "RUSTFS_BUCKET",
    "RUSTFS_ACCESS_KEY",
    "RUSTFS_SECRET_KEY",
    "RUSTFS_REGION",
    "RUSTFS_PRESIGN_TTL_SECS",
    "DEEPSEEK_ENDPOINT",
    "DEEPSEEK_MODEL",
    "DEEPSEEK_API_KEY",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub host: String,
    pub port: u16,
    pub database_url: String,
    pub logto_issuer: String,
    pub logto_jwks_uri: String,
    pub logto_audience: String,
    /// 是否启用 OTLP 导出：任一端点变量非空即启用，具体端点由导出器自行读取环境变量。
    pub otel_enabled: bool,
    pub log_level: String,
    pub rustfs: RustfsConfig,
    pub deepseek: DeepSeekConfig,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeepSeekConfig {
    pub endpoint: String,
    pub model: String,
    pub api_key: String,
}

/// RustFS（S3 兼容）对象存储配置。四项必填缺失时进程启动明确失败。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RustfsConfig {
    pub endpoint: String,
    pub bucket: String,
    pub access_key: String,
    pub secret_key: String,
    pub region: String,
    pub presign_ttl_secs: u64,
}

impl RustfsConfig {
    /// 缺失的必填环境变量名，供启动失败时逐项报告。
    pub fn missing_required(&self) -> Vec<&'static str> {
        let mut missing = Vec::new();
        if self.endpoint.trim().is_empty() {
            missing.push("RUSTFS_ENDPOINT");
        }
        if self.bucket.trim().is_empty() {
            missing.push("RUSTFS_BUCKET");
        }
        if self.access_key.trim().is_empty() {
            missing.push("RUSTFS_ACCESS_KEY");
        }
        if self.secret_key.trim().is_empty() {
            missing.push("RUSTFS_SECRET_KEY");
        }
        missing
    }
}

impl Config {
    pub fn from_env() -> Self {
        let logto_issuer = env::var("LOGTO_ISSUER").unwrap_or_default();
        let logto_jwks_uri = env::var("LOGTO_JWKS_URI")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| {
                if logto_issuer.is_empty() {
                    String::new()
                } else {
                    format!("{logto_issuer}/jwks")
                }
            });
        let port = env::var("PORT").ok().and_then(|v| v.parse().ok());
        if env::var_os("PORT").is_some() && port.is_none() {
            tracing::warn!("PORT 解析失败，回退到默认端口 3003");
        }
        Self {
            host: env::var("HOST").unwrap_or_else(|_| "0.0.0.0".to_string()),
            port: port.unwrap_or(3003),
            database_url: env::var("DATABASE_URL")
                .unwrap_or_else(|_| "postgres://qc:qc@localhost:5432/qc".to_string()),
            logto_issuer,
            logto_jwks_uri,
            logto_audience: env::var("LOGTO_AUDIENCE").unwrap_or_default(),
            otel_enabled: [
                "OTEL_EXPORTER_OTLP_ENDPOINT",
                "OTEL_EXPORTER_OTLP_TRACES_ENDPOINT",
                "OTEL_EXPORTER_OTLP_LOGS_ENDPOINT",
            ]
            .iter()
            .any(|k| env::var(k).is_ok_and(|v| !v.trim().is_empty())),
            log_level: env::var("RUST_LOG").unwrap_or_else(|_| "info".to_string()),
            rustfs: RustfsConfig {
                endpoint: env::var("RUSTFS_ENDPOINT").unwrap_or_default(),
                bucket: env::var("RUSTFS_BUCKET").unwrap_or_default(),
                access_key: env::var("RUSTFS_ACCESS_KEY").unwrap_or_default(),
                secret_key: env::var("RUSTFS_SECRET_KEY").unwrap_or_default(),
                region: env::var("RUSTFS_REGION").unwrap_or_else(|_| "us-east-1".to_string()),
                presign_ttl_secs: env::var("RUSTFS_PRESIGN_TTL_SECS")
                    .ok()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(300),
            },
            deepseek: DeepSeekConfig {
                endpoint: env::var("DEEPSEEK_ENDPOINT").unwrap_or_default(),
                model: env::var("DEEPSEEK_MODEL").unwrap_or_default(),
                api_key: env::var("DEEPSEEK_API_KEY").unwrap_or_default(),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    struct EnvGuard;

    impl EnvGuard {
        fn with_vars(vars: &[(&str, &str)]) -> Self {
            for (k, v) in vars {
                // edition 2024 中 env::set_var 为 unsafe
                unsafe { env::set_var(k, v) };
            }
            Self
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            for k in CONFIG_KEYS {
                unsafe { env::remove_var(k) };
            }
        }
    }

    #[test]
    fn uses_defaults_when_env_is_empty() {
        let _lock = ENV_LOCK.lock().unwrap();
        let _guard = EnvGuard::with_vars(&[]);
        let cfg = Config::from_env();
        assert_eq!(cfg.host, "0.0.0.0");
        assert_eq!(cfg.port, 3003);
        assert_eq!(cfg.database_url, "postgres://qc:qc@localhost:5432/qc");
        assert_eq!(cfg.logto_issuer, "");
        assert_eq!(cfg.logto_jwks_uri, "");
        assert_eq!(cfg.logto_audience, "");
        assert!(!cfg.otel_enabled);
        assert_eq!(cfg.log_level, "info");
    }

    #[test]
    fn parses_explicit_values() {
        let _lock = ENV_LOCK.lock().unwrap();
        let _guard = EnvGuard::with_vars(&[
            ("HOST", "127.0.0.1"),
            ("PORT", "9000"),
            ("DATABASE_URL", "postgres://u:p@db:5432/app"),
            ("LOGTO_ISSUER", "https://auth.example.com/oidc"),
            ("LOGTO_AUDIENCE", "qc-api"),
            ("OTEL_EXPORTER_OTLP_ENDPOINT", "http://collector:4318"),
            ("RUST_LOG", "debug"),
        ]);
        let cfg = Config::from_env();
        assert_eq!(cfg.host, "127.0.0.1");
        assert_eq!(cfg.port, 9000);
        assert_eq!(cfg.database_url, "postgres://u:p@db:5432/app");
        assert_eq!(cfg.logto_issuer, "https://auth.example.com/oidc");
        assert_eq!(cfg.logto_jwks_uri, "https://auth.example.com/oidc/jwks");
        assert_eq!(cfg.logto_audience, "qc-api");
        assert!(cfg.otel_enabled);
        assert_eq!(cfg.log_level, "debug");
    }

    #[test]
    fn jwks_uri_can_be_overridden() {
        let _lock = ENV_LOCK.lock().unwrap();
        let _guard = EnvGuard::with_vars(&[
            ("LOGTO_ISSUER", "https://auth.example.com"),
            ("LOGTO_JWKS_URI", "https://auth.example.com/keys/jwks"),
        ]);
        let cfg = Config::from_env();
        assert_eq!(cfg.logto_jwks_uri, "https://auth.example.com/keys/jwks");
    }

    #[test]
    fn blank_jwks_uri_uses_issuer_default() {
        let _lock = ENV_LOCK.lock().unwrap();
        let _guard = EnvGuard::with_vars(&[
            ("LOGTO_ISSUER", "https://auth.example.com/oidc"),
            ("LOGTO_JWKS_URI", "  "),
        ]);
        let cfg = Config::from_env();
        assert_eq!(cfg.logto_jwks_uri, "https://auth.example.com/oidc/jwks");
    }

    #[test]
    fn blank_otel_endpoint_treated_as_unset() {
        let _lock = ENV_LOCK.lock().unwrap();
        let _guard = EnvGuard::with_vars(&[("OTEL_EXPORTER_OTLP_ENDPOINT", "  ")]);
        let cfg = Config::from_env();
        assert!(!cfg.otel_enabled);
    }

    #[test]
    fn per_signal_endpoint_alone_enables_otel() {
        let _lock = ENV_LOCK.lock().unwrap();
        let _guard = EnvGuard::with_vars(&[(
            "OTEL_EXPORTER_OTLP_TRACES_ENDPOINT",
            "http://collector:4318/v1/traces",
        )]);
        let cfg = Config::from_env();
        assert!(cfg.otel_enabled);
    }

    #[test]
    fn rustfs_defaults_are_empty_with_sensible_fallbacks() {
        let _lock = ENV_LOCK.lock().unwrap();
        let _guard = EnvGuard::with_vars(&[]);
        let cfg = Config::from_env();
        assert_eq!(
            cfg.rustfs.missing_required(),
            vec![
                "RUSTFS_ENDPOINT",
                "RUSTFS_BUCKET",
                "RUSTFS_ACCESS_KEY",
                "RUSTFS_SECRET_KEY"
            ]
        );
        assert_eq!(cfg.rustfs.region, "us-east-1");
        assert_eq!(cfg.rustfs.presign_ttl_secs, 300);
    }

    #[test]
    fn rustfs_parses_explicit_values() {
        let _lock = ENV_LOCK.lock().unwrap();
        let _guard = EnvGuard::with_vars(&[
            ("RUSTFS_ENDPOINT", "http://rustfs:9000"),
            ("RUSTFS_BUCKET", "qc-files"),
            ("RUSTFS_ACCESS_KEY", "ak"),
            ("RUSTFS_SECRET_KEY", "sk"),
            ("RUSTFS_REGION", "cn-north-1"),
            ("RUSTFS_PRESIGN_TTL_SECS", "600"),
        ]);
        let cfg = Config::from_env();
        assert!(cfg.rustfs.missing_required().is_empty());
        assert_eq!(cfg.rustfs.endpoint, "http://rustfs:9000");
        assert_eq!(cfg.rustfs.bucket, "qc-files");
        assert_eq!(cfg.rustfs.access_key, "ak");
        assert_eq!(cfg.rustfs.secret_key, "sk");
        assert_eq!(cfg.rustfs.region, "cn-north-1");
        assert_eq!(cfg.rustfs.presign_ttl_secs, 600);
    }

    #[test]
    fn rustfs_invalid_ttl_falls_back_to_default() {
        let _lock = ENV_LOCK.lock().unwrap();
        let _guard = EnvGuard::with_vars(&[("RUSTFS_PRESIGN_TTL_SECS", "abc")]);
        let cfg = Config::from_env();
        assert_eq!(cfg.rustfs.presign_ttl_secs, 300);
    }
}
