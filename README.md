# QC 检测报告管理 — 后端骨架

QC 检测报告管理系统的后端服务（Rust / axum / Postgres）。本阶段交付基础设施骨架：Docker 一键启动、Logto JWT 认证、OTLP 遥测、健康检查与 CI。

## 快速开始

```bash
docker compose up --build
```

启动后（容器内监听 3000，compose 发布到宿主机 **3013**，可用 `APP_PORT` 覆盖）：

- `GET http://localhost:3013/healthz` — 健康检查（公开，含数据库连通性）
- `GET http://localhost:3013/openapi.json` — OpenAPI 机器可读接口合约（公开）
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

## API

除 `/healthz` 外所有接口要求 `Authorization: Bearer <token>`。

### 客户

| 方法 | 路径 | 说明 |
| --- | --- | --- |
| `GET` | `/api/v1/customers` | 客户列表 |
| `POST` | `/api/v1/customers` | 创建客户，body `{"name": "..."}`，重名返回 409 |
| `PATCH` | `/api/v1/customers/{id}` | 改名，body `{"name": "..."}` |
| `DELETE` | `/api/v1/customers/{id}` | 删除客户；名下有模板时返回 409 |

### 报告模板

| 方法 | 路径 | 说明 |
| --- | --- | --- |
| `POST` | `/api/v1/customers/{customer_id}/templates` | 上传 Excel 原件（multipart 字段 `file`），产品型号与版本号暂为空，状态为"待确认" |
| `GET` | `/api/v1/customers/{customer_id}/templates` | 该客户模板版本列表（含产品型号、状态） |
| `GET` | `/api/v1/templates/{id}` | 单版本详情（产品型号、状态），确认阶段查看 |
| `POST` | `/api/v1/templates/{id}/activate` | 待确认 → 当前生效；须已确认产品型号，同型号旧版本变为已替代 |
| `POST` | `/api/v1/templates/{id}/product-model` | 确认阶段设置/修改产品型号，body `{"name": "..."}`，确认时按型号分配版本号 |
| `GET` | `/api/v1/product-models?q=...` | 产品型号列表与搜索 |
| `GET` | `/api/v1/templates/{id}/file` | 下载 Excel 原件 |
| `POST` | `/api/v1/templates/{id}/parse` | 创建或复用异步模板解析任务，返回 202 |
| `GET` | `/api/v1/templates/{id}/parse-suggestion` | 查看 AI/本地解析建议；建议可通过检测项核对接口修改 |

产品型号不单独维护：由大模型从 Excel 中自动提取（见 ticket 03）后，在确认阶段通过 `product-model` 接口查看与修改。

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
| `OTEL_EXPORTER_OTLP_HEADERS` | （空） | OTLP 请求头；OpenObserve Basic 认证使用 URL 编码后的 `authorization=Basic%20<base64(user:password)>` |
| `OTEL_SERVICE_NAME` | `unknown_service` | 遥测中的服务名，本项目建议设为 `qc-backend` |
| `OTEL_RESOURCE_ATTRIBUTES` | （空） | 资源属性，本地环境建议设为 `service.namespace=qc,deployment.environment.name=development` |
| `RUST_LOG` | `info` | 日志级别 |
| `RUSTFS_ENDPOINT` | （必填） | RustFS S3 API 地址 |
| `RUSTFS_BUCKET` | （必填） | 已预先创建的私有 bucket；服务不会自动创建 |
| `RUSTFS_ACCESS_KEY` | （必填） | RustFS 访问键 |
| `RUSTFS_SECRET_KEY` | （必填） | RustFS 密钥 |
| `RUSTFS_REGION` | `us-east-1` | S3 签名区域 |
| `RUSTFS_PRESIGN_TTL_SECS` | `300` | 下载预签名 URL 有效期 |
| `DEEPSEEK_ENDPOINT` | （空） | DeepSeek OpenAI-compatible endpoint；为空时使用本地 xlsx 校验 fallback |
| `DEEPSEEK_MODEL` | `deepseek-chat` | DeepSeek 模型名 |
| `DEEPSEEK_API_KEY` | （空） | DeepSeek 凭证；配置 endpoint 时必填 |

`LOGTO_ISSUER` 未配置时受保护接口拒绝所有请求（deny-by-default）。

## 本地开发

首次安装时，使用具备创建角色/数据库权限的 Postgres 管理员连接系统库。脚本会先创建应用角色 `qc`，再创建开发库和测试库；脚本幂等，不会删除已有数据：

```bash
psql "postgres://postgres:<管理员密码>@localhost:5432/postgres" \
  -v APP_ROLE=qc -v APP_PASSWORD=qc \
  -f scripts/create-postgres-databases.sql
```

如果不希望使用默认的开发密码，可替换 `APP_PASSWORD`，并同步修改 `.env` / `.env.test` 中的连接串密码。

本机数据库为 base-postgres 容器（`127.0.0.1:5432`），开发库为 `qc_go`，测试库为 `qc_go_test`。连接串见本地 `.env`（不提交到仓库），按需导出：

```bash
cp .env.example .env  # 首次配置；填写 Logto 和 RustFS 凭证
set -a && source .env && set +a   # 读取本地 DATABASE_URL
cargo test        # 单元 + 集成测试；PgRepo 集成测试未设 DATABASE_URL 时自动跳过
cargo clippy --all-targets -- -D warnings
cargo fmt --check
cargo run         # 启动时自动执行数据库迁移
```

测试环境使用独立数据库和 RustFS bucket。配置 `.env.test` 后显式加载，避免测试清空开发库：

```bash
set -a && source .env.test && set +a
cargo test --test pg_repo_test
```

`.env.test` 不提交仓库；建议使用 `qc_go_test` 数据库、`qc-test` 私有 bucket 和仅允许访问该 bucket 的 RustFS 凭证。

如果使用项目的 Docker Compose，容器内数据库主机名是 `db`，不是 `localhost`；宿主机本地 `cargo run` 则使用 `.env` 中的 `localhost:5432`。

## 认证

所有 `/api/v1/*` 接口要求 `Authorization: Bearer <token>`。token 由 Logto 签发（RS256），服务端按 `kid` 从 JWKS 端点拉取公钥校验签名、issuer、audience 与有效期，密钥结果缓存 1 小时。

## 遥测

日志以结构化 JSON 输出到 stdout；设置 `OTEL_EXPORTER_OTLP_ENDPOINT`（或 per-signal 变量）后，**traces 与 logs 双信号**经 OTLP/HTTP 批量导出：请求级 span 和响应事件默认以 `INFO` 记录，失败事件以 `ERROR` 记录；span 外日志（启动、警告、错误）通过 logs signal 一并送达。进程收到 Ctrl+C 或 SIGTERM 时会先停止接收请求，再冲刷批量遥测数据。端点语义遵循 OpenTelemetry 规范（见环境变量表），可指向本地 collector、OpenObserve 或其他 OTLP/HTTP 接入端点。

## 架构说明

- `src/config.rs` — 环境变量配置（含测试）
- `src/auth.rs` — JWT 校验（`TokenValidator`）+ 密钥提供抽象（`KeyProvider`，测试注入内存 JWKS）
- `src/db.rs` — 数据库连通性探测（`Pinger` 抽象）
- `src/repo/` — 数据访问 seam：`Repo` trait、Postgres 实现、测试用内存实现
- `src/api.rs` — API 错误响应（`RepoError` → HTTP 状态码）
- `src/customers.rs` / `src/templates.rs` — 客户与报告模板 HTTP handlers
- `src/telemetry.rs` — tracing + OTLP 初始化
- `src/app.rs` — 路由组装与健康检查
- `migrations/` — sqlx 迁移（启动时自动执行）
- `src/storage.rs` — RustFS 对象存储 seam、预签名下载与存量模板迁移
- `src/jobs.rs` — Postgres/内存任务队列、去重、租约领取与 worker
- `src/template_parser.rs` — 模板解析供应商 seam、DeepSeek/local fallback 与解析任务处理器
- `tests/` — 集成测试（真实 RSA 密钥对签发/校验 token，内存 repo 注入）
