use std::sync::Arc;

use anyhow::Context;
use qc_backend::{
    app::AppState,
    auth::{RemoteJwks, TokenValidator},
    config::Config,
    db::PgPinger,
    repo::PgRepo,
    telemetry,
};
use sqlx::postgres::PgPoolOptions;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let config = Config::from_env();
    anyhow::ensure!(
        config.logto_issuer.is_empty() || !config.logto_audience.is_empty(),
        "已配置 LOGTO_ISSUER 时必须同时配置 LOGTO_AUDIENCE，否则 audience 校验会被静默跳过"
    );
    let _telemetry = telemetry::init(&config)?;

    if config.logto_jwks_uri.is_empty() {
        tracing::warn!("LOGTO_ISSUER 未配置，受保护接口将拒绝所有请求");
    }

    let pool = PgPoolOptions::new()
        .max_connections(5)
        .connect(&config.database_url)
        .await
        .context("连接数据库失败")?;

    sqlx::migrate!()
        .run(&pool)
        .await
        .context("执行数据库迁移失败")?;

    let state = AppState {
        pinger: Arc::new(PgPinger(pool.clone())),
        auth: Arc::new(TokenValidator::new(
            Arc::new(RemoteJwks::new(config.logto_jwks_uri)),
            &config.logto_issuer,
            &config.logto_audience,
        )),
        repo: Arc::new(PgRepo::new(pool)),
    };

    let app = qc_backend::build_router(state);
    let addr = format!("{}:{}", config.host, config.port);
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .with_context(|| format!("监听 {addr} 失败"))?;
    tracing::info!(addr, "qc-backend 已启动");
    axum::serve(listener, app).await?;
    Ok(())
}
