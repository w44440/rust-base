# 03 — RustFS 文件存储与 Postgres 异步任务基础

**What to build:** 把文件内容统一迁移到已部署的 RustFS（S3 兼容），Postgres 只保存元数据与对象键；同时提供 Postgres 持久化任务表和后端 worker，供后续模板解析与归档 OCR 使用。不引入 Redis 或独立消息队列。

**Blocked by:** 02 — 客户、全局产品型号与模板元数据

**Status:** completed

- [x] 定义可替换的对象存储接口，生产实现连接 RustFS，测试实现不依赖外部服务
- [x] 使用一个预先创建的私有 bucket，按 `templates/`、`pending-reports/`、`archive-batches/`、`reports/` 前缀组织对象
- [x] 下载前验证 Logto 身份，再签发短时 URL；对象不得公开访问
- [x] 启动时检查 bucket 可用但不自动创建，配置缺失或不可用时明确失败
- [x] 把现有模板 Excel `bytea` 迁移到对象存储，数据库保留对象键、文件名、媒体类型、大小和校验值
- [x] 提供 Postgres 任务表与 worker，支持处理中、待确认、失败、完成状态，服务重启后可恢复
- [x] 多实例通过数据库并发控制避免重复领取；任务重试幂等，不重复创建业务草稿
- [x] 为对象存储、任务领取、失败恢复与并发幂等提供自动化测试
