use std::sync::Arc;

use anyhow::Context;
use qc_backend::{
    app::AppState,
    auth::{RemoteJwks, TokenValidator},
    config::Config,
    db::PgPinger,
    jobs::{JobQueue, PgJobQueue, Worker},
    repo::PgRepo,
    storage::{ObjectStore, S3Store, migrate_legacy_template_files},
    telemetry,
    template_parser::{DeepSeekConfig, DeepSeekParser, LocalXlsxParser, TemplateParseProcessor},
};
use sqlx::postgres::PgPoolOptions;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // 本地开发自动加载项目根目录的 .env；生产环境仍可直接注入环境变量。
    dotenvy::dotenv().ok();
    let config = Config::from_env();
    anyhow::ensure!(
        config.logto_issuer.is_empty() || !config.logto_audience.is_empty(),
        "已配置 LOGTO_ISSUER 时必须同时配置 LOGTO_AUDIENCE，否则 audience 校验会被静默跳过"
    );
    let _telemetry = telemetry::init(&config)?;

    if config.logto_issuer.is_empty() {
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

    let missing = config.rustfs.missing_required();
    anyhow::ensure!(
        missing.is_empty(),
        "RustFS 配置缺失：{}",
        missing.join(", ")
    );
    let storage: Arc<dyn ObjectStore> = Arc::new(S3Store::new(&config.rustfs)?);
    storage
        .check_bucket()
        .await
        .context("RustFS bucket 检查失败")?;
    migrate_legacy_template_files(&pool, storage.as_ref())
        .await
        .context("迁移模板文件到 RustFS 失败")?;

    let repo: Arc<dyn qc_backend::repo::Repo> = Arc::new(PgRepo::new(pool.clone()));
    let jobs: Arc<dyn JobQueue> = Arc::new(PgJobQueue::new(pool.clone()));
    let parser: Arc<dyn qc_backend::template_parser::TemplateParser> =
        if config.deepseek.endpoint.trim().is_empty() {
            Arc::new(LocalXlsxParser)
        } else {
            Arc::new(DeepSeekParser::new(DeepSeekConfig {
                endpoint: config.deepseek.endpoint.clone(),
                model: config.deepseek.model.clone(),
                api_key: config.deepseek.api_key.clone(),
            })?)
        };
    let processor = Arc::new(TemplateParseProcessor {
        repo: repo.clone(),
        storage: storage.clone(),
        parser: parser.clone(),
    });
    let worker = Worker {
        queue: jobs.clone(),
        processor,
        owner: format!("template-parser-{}", uuid::Uuid::new_v4()),
        lease: std::time::Duration::from_secs(60),
    };
    tokio::spawn(async move {
        if let Err(error) = worker.run_forever(std::time::Duration::from_secs(2)).await {
            tracing::error!(%error, "模板解析 worker 停止");
        }
    });

    let state = AppState {
        pinger: Arc::new(PgPinger(pool.clone())),
        auth: Arc::new(TokenValidator::new(
            Arc::new(RemoteJwks::new(config.logto_jwks_uri)),
            &config.logto_issuer,
            &config.logto_audience,
        )),
        repo,
        storage,
        presign_ttl: std::time::Duration::from_secs(config.rustfs.presign_ttl_secs),
        jobs,
    };

    let app = qc_backend::build_router(state);
    let addr = format!("{}:{}", config.host, config.port);
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .with_context(|| format!("监听 {addr} 失败"))?;
    tracing::info!(addr, "qc-backend 已启动");
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    tracing::info!("qc-backend 已停止");
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        tokio::signal::ctrl_c()
            .await
            .expect("安装 Ctrl+C 信号处理器失败");
    };

    #[cfg(unix)]
    let terminate = async {
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("安装 SIGTERM 信号处理器失败")
            .recv()
            .await;
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }

    tracing::info!("收到停止信号，等待请求完成并冲刷遥测数据");
}
