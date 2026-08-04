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
}

impl Config {
    pub fn from_env() -> Self {
        let logto_issuer = env::var("LOGTO_ISSUER").unwrap_or_default();
        let logto_jwks_uri = env::var("LOGTO_JWKS_URI").unwrap_or_else(|_| {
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
}
