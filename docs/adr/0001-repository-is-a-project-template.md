# 仓库作为项目生成模板

本仓库是通过 `cargo-generate` 生成的 Rust Web 服务基础模板，只提供 Axum、Postgres、Logto、S3-compatible、DeepSeek、OpenAPI 与 OTLP 等基础设施能力，不预设业务领域、业务接口或业务数据库 schema。模板只渲染 Cargo 包名及其派生的 Rust crate 名；Logto、S3、数据库和遥测标识仍由环境配置提供。由模板创建的新项目应在第一个明确需求出现时替换占位迁移，并按实际领域逐步建立 `CONTEXT.md` 与后续 ADR；这样可以复用已验证的工程骨架，同时避免把示例业务演变成长期包袱。
