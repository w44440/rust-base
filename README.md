# rust-base

`rust-base` 是一个可直接运行的 GitHub Rust Web 服务模板。它预置 Axum、Postgres/sqlx、Logto JWT、S3-compatible 对象存储、DeepSeek、OpenAPI、OTLP 遥测和 CI，但不包含任何业务领域、业务接口或业务表。

## 从模板创建项目

1. 在 GitHub 仓库设置中启用 **Template repository**。
2. 使用 **Use this template** 创建新仓库。
3. 全局替换 `rust-base`、`rust_base` 和 `rust-base-api` 为新项目名称。
4. 替换 `migrations/0001_create_migration_probe.sql` 为项目的第一条真实迁移。
5. 第一个业务术语确定后创建 `CONTEXT.md`；需要记录难以逆转的架构取舍时继续添加 ADR。

## 前置依赖

- Rust stable
- PostgreSQL
- 一个已创建的私有 S3-compatible bucket
- Logto 应用
- DeepSeek API 凭证

本项目暂不提供 Docker 镜像或 Docker Compose 部署。

## 创建数据库

编辑脚本中的角色名、密码和数据库名，再用 PostgreSQL 管理员账号连接 `postgres` 数据库执行：

```bash
psql "postgres://postgres:<管理员密码>@localhost:5432/postgres" \
  -v ON_ERROR_STOP=1 \
  -f scripts/create-postgres-databases.sql
```

脚本使用普通 SQL，一次创建应用角色、运行库和测试库。它不会删除或修改已有对象；名称已存在时会报错并停止。

## 配置

运行与测试使用相同的配置键、不同的环境文件：

```bash
cp .env.example .env
cp .env.example .env.test
```

把 `.env` 的 `DATABASE_URL` 指向运行库，把 `.env.test` 指向名称以 `_test` 结尾的专用测试库。两个文件都不会提交到 Git。

关键配置：

| 变量 | 说明 |
| --- | --- |
| `DATABASE_URL` | Postgres 连接串 |
| `LOGTO_ISSUER` | Logto OIDC issuer，必填 |
| `LOGTO_JWKS_URI` | JWKS 地址；留空时使用 `{issuer}/jwks` |
| `LOGTO_AUDIENCE` | JWT audience，必填 |
| `S3_ENDPOINT` | S3-compatible endpoint，必填 |
| `S3_BUCKET` | 已存在的私有 bucket，必填 |
| `S3_ACCESS_KEY` / `S3_SECRET_KEY` | S3 凭证，必填 |
| `S3_REGION` | S3 签名区域，默认 `us-east-1` |
| `DEEPSEEK_ENDPOINT` | OpenAI-compatible chat completions 地址，必填 |
| `DEEPSEEK_MODEL` | 模型名，必填 |
| `DEEPSEEK_API_KEY` | DeepSeek 凭证，必填 |
| `OTEL_EXPORTER_OTLP_ENDPOINT` | 可选 OTLP 网关地址 |
| `RUST_LOG` | 日志级别，默认 `info` |

启动时会连接数据库、自动执行迁移并检查 S3 bucket。Logto 和 DeepSeek 只校验配置完整性，不在启动时发送外部请求。

## 使用 `mc` 创建 S3 bucket

```bash
mc alias set rust-base "$S3_ENDPOINT" "$S3_ACCESS_KEY" "$S3_SECRET_KEY"
mc mb --ignore-existing "rust-base/$S3_BUCKET"
```

## 运行与检查

```bash
cargo run
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release --locked
```

本地 `cargo test` 必须存在 `.env.test`。迁移测试会重建测试库的 `public` schema，并在操作前强制确认当前数据库名以 `_test` 结尾。CI 使用临时 Postgres 实例，不读取 `.env.test`。

## HTTP 接口

| 方法 | 路径 | 认证 | 说明 |
| --- | --- | --- | --- |
| `GET` | `/healthz` | 否 | 进程存活检查，不访问外部依赖 |
| `GET` | `/readyz` | 否 | 检查 Postgres 与 S3 是否就绪 |
| `GET` | `/openapi.json` | 否 | OpenAPI 3.1 合约 |
| `GET` | `/api/v1/whoami` | Bearer JWT | 返回当前 Logto 用户 |

## 项目结构

- `src/app.rs`：路由、应用状态、健康与就绪检查
- `src/auth.rs`：Logto JWT 与 JWKS 缓存
- `src/config.rs`：环境配置与启动校验
- `src/db.rs`：Postgres 连通性检查
- `src/storage.rs`：S3-compatible 对象存储接口与实现
- `src/deepseek.rs`：通用 DeepSeek 对话客户端
- `src/openapi.rs`：OpenAPI 合约
- `src/telemetry.rs`：结构化日志与 OTLP
- `migrations/`：sqlx 迁移
- `docs/adr/`：架构决策记录

模板定位与边界见 [ADR 0001](docs/adr/0001-repository-is-a-github-template.md)。
