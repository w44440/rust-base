# 01 — 基础设施骨架

**What to build:** 系统在 Docker 中跑起来，请求能过认证、日志能采到、健康可探活。Rust 后端 (axum) + Postgres 由 docker compose 拉起；所有 API 校验 Logto 签发的 JWT；应用日志与追踪经 OpenTelemetry OTLP 送到 Observe；提供健康检查接口；CI 保证构建通过。

**Blocked by:** None — can start immediately

**Status:** ready-for-agent

- [ ] docker compose 一键启动后端与数据库，健康检查接口返回正常
- [ ] 未带有效 Logto token 的请求被拒绝，带 token 的请求放行
- [ ] 请求日志/错误日志通过 OTLP 到达 Observe 平台可查询
- [ ] CI 流水线完成编译与测试，产物可打镜像
