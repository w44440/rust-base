# QC 检测报告管理 — 后端骨架

QC 检测报告管理系统的后端服务（Rust / axum / Postgres）。本阶段交付基础设施骨架：Docker 一键启动、Logto JWT 认证、OTLP 遥测、健康检查与 CI。

## 快速开始

```bash
docker compose up --build
```

启动后（容器内监听 3000，compose 发布到宿主机 **3013**，可用 `APP_PORT` 覆盖）：

- `GET http://localhost:3013/healthz` — 健康检查（公开，含数据库连通性）
- `GET http://localhost:3013/api/v1/whoami` — 受保护接口示例（需有效 Logto token）

```bash
# 健康检查
curl http://localhost:3013/healthz
# {"status":"ok","db":"up"}

# 未带 token → 401
curl -i http://localhost:3013/api/v1/whoami

# 带有效 Logto token
curl -H "Authorization: Bearer <token>" http://localhost:3013/api/v1/whoami
```

端口约定：`cargo run` 本机开发默认 **3003**，容器内固定 **3000**，compose 对外发布 **3013**——三者同机运行互不冲突。

## 环境变量

| 变量 | 默认值 | 说明 |
| --- | --- | --- |
| `HOST` | `0.0.0.0` | 监听地址 |
| `PORT` | `3003` | 监听端口（compose 中显式设为 3000） |
| `DATABASE_URL` | `postgres://qc:qc@localhost:5432/qc` | Postgres 连接串 |
| `LOGTO_ISSUER` | （空） | Logto OIDC issuer，如 `https://auth.example.com/oidc` |
| `LOGTO_JWKS_URI` | `{issuer}/jwks` | JWKS 端点，可显式覆盖 |
| `LOGTO_AUDIENCE` | （空） | 期望的 JWT audience；配置了 `LOGTO_ISSUER` 时必填，否则服务启动即报错 |
| `OTEL_EXPORTER_OTLP_ENDPOINT` | （空） | OTLP 网关 host（如 `http://collector:4318`），导出器自动追加 `/v1/traces`、`/v1/logs`；完整 URL 用 `OTEL_EXPORTER_OTLP_TRACES_ENDPOINT` / `OTEL_EXPORTER_OTLP_LOGS_ENDPOINT`。不设置则仅输出 JSON 日志 |
| `RUST_LOG` | `info` | 日志级别 |

`LOGTO_ISSUER` 未配置时受保护接口拒绝所有请求（deny-by-default）。

## 本地开发

```bash
cargo test        # 单元 + 集成测试
cargo clippy --all-targets -- -D warnings
cargo fmt --check
cargo run         # 需本机已有 Postgres（默认 postgres://qc:qc@localhost:5432/qc，可用 DATABASE_URL 覆盖）
```

## 认证

所有 `/api/v1/*` 接口要求 `Authorization: Bearer <token>`。token 由 Logto 签发（RS256），服务端按 `kid` 从 JWKS 端点拉取公钥校验签名、issuer、audience 与有效期，密钥结果缓存 1 小时。

## 遥测

日志以结构化 JSON 输出到 stdout；设置 `OTEL_EXPORTER_OTLP_ENDPOINT`（或 per-signal 变量）后，**traces 与 logs 双信号**经 OTLP/HTTP 批量导出：请求级 span 由 `TraceLayer` 产生，span 外日志（启动、警告、错误）通过 logs signal 一并送达。端点语义遵循 OpenTelemetry 规范（见环境变量表），可指向本地 collector 或 Observe 的 OTLP 接入端点。

## 架构说明

- `src/config.rs` — 环境变量配置（含测试）
- `src/auth.rs` — JWT 校验（`TokenValidator`）+ 密钥提供抽象（`KeyProvider`，测试注入内存 JWKS）
- `src/db.rs` — 数据库连通性探测（`Pinger` 抽象）
- `src/telemetry.rs` — tracing + OTLP 初始化
- `src/app.rs` — 路由组装与健康检查
- `tests/` — 集成测试（真实 RSA 密钥对签发/校验 token）
