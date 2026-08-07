# rust-base

`rust-base` 是一个通过 `cargo-generate` 创建的 Rust Web 服务模板。它预置 Axum、Postgres/sqlx、Logto JWT、S3-compatible 对象存储、DeepSeek、OpenAPI、OTLP 遥测和 CI，但不包含任何业务领域、业务接口或业务表。

## 从模板创建项目

1. 安装 `cargo-generate`：

   ```bash
   cargo install cargo-generate --locked
   ```

2. 从模板生成项目，`--name` 同时决定目录名和 Cargo 包名：

   ```bash
   cargo generate --git https://github.com/w44440/rust-base.git --name my-service
   cd my-service
   ```

   `cargo-generate` 会把 Cargo 包名设为 `my-service`，并在 Rust 代码中使用合法的 crate 名 `my_service`。Logto audience、S3 bucket、数据库和 OTEL 服务名仍由环境配置决定，不会根据包名自动替换。

3. 替换 `migrations/0001_create_migration_probe.sql` 为项目的第一条真实迁移。
4. 第一个业务术语确定后创建 `CONTEXT.md`；需要记录难以逆转的架构取舍时继续添加 ADR。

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

## 配置 Logto

### 1. 创建 API Resource

在 Logto Console 中打开 **API resources**，创建一个 API resource：

- **名称**：填写项目名称，例如 `rust-base API`。
- **标识符（API identifier）**：填写一个稳定的 URL 或 URI，例如 `https://rust-base.example.com/api`。

这个标识符就是 JWT 的 `aud`（audience），需要与 `LOGTO_AUDIENCE` 完全一致。创建后不要随意修改；如果修改，必须同步更新服务配置以及客户端请求 token 时使用的 resource。

### 2. 创建应用

在 **Applications** 中创建与前端类型匹配的应用（例如 SPA、传统 Web 或 Mobile）。在应用设置中允许它访问刚才创建的 API resource，并按需要配置 redirect URI、退出登录 URI 和允许的 origin。

如果只想用脚本或后端服务调用 API，也可以创建 Machine-to-machine application，并授予它访问该 API resource 所需的权限。

### 3. 填写环境变量

将 `.env.example` 复制为 `.env`，填写 Logto 租户的 OIDC issuer 和 API resource 标识符：

```dotenv
LOGTO_ISSUER=https://<你的租户>.logto.app/oidc
LOGTO_JWKS_URI=
LOGTO_AUDIENCE=https://rust-base.example.com/api
```

`LOGTO_ISSUER` 必须与 Logto 签发 token 中的 `iss` 完全一致。`LOGTO_JWKS_URI` 通常留空，服务会自动使用 `${LOGTO_ISSUER}/jwks`；只有在使用代理或自定义 JWKS 地址时才需要显式填写。

启动服务后，客户端需要请求目标为该 API resource 的 access token，并在 API 请求中携带：

```http
Authorization: Bearer <access_token>
```

服务会校验 token 的签名、issuer、audience 和有效期。当前模板不限制具体 scope 或 role；业务项目可以在此基础上增加权限校验。

## 通过 APISIX 暴露 API

### 前端、APISIX 与后端的关系

前端、APISIX 和 Rust API 使用同一个 Logto 租户，但承担不同角色：

| 项目 | 作用 | 对应配置 |
| --- | --- | --- |
| 前端 Application | 登录并申请访问 API 的 access token | 前端 Application 配置 API Resource |
| API Resource | 表示 token 要访问哪个 API，决定 JWT 的 `aud` | 后端的 `LOGTO_AUDIENCE` |
| APISIX | 校验 access token 后转发请求 | Issuer 或 OIDC discovery 配置 |
| Rust API | 再次校验同一个 access token | `LOGTO_ISSUER`、`LOGTO_JWKS_URI`、`LOGTO_AUDIENCE` |

请求使用同一个 access token：前端申请目标为 API Resource 的 token，APISIX 和 Rust API 都使用相同的 issuer、JWKS 和 audience 校验它。这里不需要额外创建 M2M Application；APISIX 不负责申请 token。

生产环境中，Rust 服务可以只监听内网地址，由 APISIX 作为唯一的对外入口：

```text
客户端 ── Bearer token ──> APISIX ── Authorization ──> Rust 后端
                              │                         │
                              └─ 第一层校验                └─ 后端再次校验
```

当前后端需要收到原始的 `Authorization: Bearer <access_token>` 请求头。APISIX 的 upstream 指向 Rust 服务的内网地址，并且必须透传该请求头，不能改成只传递未经保护的用户身份请求头。

Rust 后端配置 Logto：

```dotenv
LOGTO_ISSUER=https://<你的租户>.logto.app/oidc
LOGTO_AUDIENCE=<Logto API Resource Identifier>
```

APISIX 使用 Logto 的 issuer 或 OIDC discovery 配置获取验证信息。它校验通过后透传原始的 `Authorization: Bearer <access_token>` 请求头；Rust 后端再用自己的配置校验同一个 token。

后端不应直接暴露公网，只允许 APISIX 访问其监听端口。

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

模板定位与边界见 [ADR 0001](docs/adr/0001-repository-is-a-project-template.md)。
