use anyhow::Context;
use opentelemetry::trace::TracerProvider;
use opentelemetry_sdk::{logs::SdkLoggerProvider, trace::SdkTracerProvider};
use tracing_subscriber::{EnvFilter, layer::SubscriberExt, util::SubscriberInitExt};

use crate::config::Config;

/// 持有 tracer/logger provider 以在进程退出时冲刷并关闭导出器。
pub struct TelemetryGuard {
    tracer: Option<SdkTracerProvider>,
    logger: Option<SdkLoggerProvider>,
}

impl Drop for TelemetryGuard {
    fn drop(&mut self) {
        let shutdowns = [
            ("tracer", self.tracer.as_ref().map(|p| p.shutdown())),
            ("logger", self.logger.as_ref().map(|p| p.shutdown())),
        ];
        for (name, result) in shutdowns {
            if let Some(Err(e)) = result {
                tracing::error!(error = %e, "关闭 OTLP {name} 失败");
            }
        }
    }
}

/// 初始化日志与追踪：结构化 JSON 日志输出到 stdout；
/// 配置了任一端点变量（OTEL_EXPORTER_OTLP_ENDPOINT 或 per-signal 的
/// *_TRACES_ENDPOINT / *_LOGS_ENDPOINT）时，traces 与 logs 经 OTLP/HTTP 批量导出。
///
/// endpoint 遵循 OpenTelemetry 规范语义，由导出器自行读取环境变量：
/// 完整 URL 用 `OTEL_EXPORTER_OTLP_TRACES_ENDPOINT` / `OTEL_EXPORTER_OTLP_LOGS_ENDPOINT`，
/// 仅给 host 时用 `OTEL_EXPORTER_OTLP_ENDPOINT`（导出器自动追加 /v1/traces、/v1/logs）。
pub fn init(config: &Config) -> anyhow::Result<TelemetryGuard> {
    let filter = EnvFilter::try_new(&config.log_level)
        .context("解析 RUST_LOG 失败")?
        .add_directive("hyper=info".parse()?)
        .add_directive("reqwest=info".parse()?)
        .add_directive("sqlx=warn".parse()?)
        .add_directive("rustls=warn".parse()?);

    let registry = tracing_subscriber::registry().with(filter).with(
        tracing_subscriber::fmt::layer()
            .json()
            .with_current_span(true)
            .with_span_list(true),
    );

    if !config.otel_enabled {
        registry.init();
        return Ok(TelemetryGuard {
            tracer: None,
            logger: None,
        });
    }

    let tracer_provider = SdkTracerProvider::builder()
        .with_batch_exporter(
            opentelemetry_otlp::SpanExporter::builder()
                .with_http()
                .build()
                .context("构建 OTLP span 导出器失败")?,
        )
        .build();
    let tracer = tracer_provider.tracer(env!("CARGO_PKG_NAME"));

    let logger_provider = SdkLoggerProvider::builder()
        .with_batch_exporter(
            opentelemetry_otlp::LogExporter::builder()
                .with_http()
                .build()
                .context("构建 OTLP log 导出器失败")?,
        )
        .build();

    registry
        .with(tracing_opentelemetry::layer().with_tracer(tracer))
        .with(
            opentelemetry_appender_tracing::layer::OpenTelemetryTracingBridge::new(
                &logger_provider,
            ),
        )
        .init();

    tracing::info!("OTLP 追踪与日志已启用");
    Ok(TelemetryGuard {
        tracer: Some(tracer_provider),
        logger: Some(logger_provider),
    })
}
