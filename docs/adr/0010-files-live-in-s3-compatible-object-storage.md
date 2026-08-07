# 文件内容存入 S3 兼容对象存储

报告模板 Excel、待盖章 PDF、最终检测报告 PDF 和报告归档批次原始文件统一存入已部署的 RustFS，后端通过 S3 兼容 API 访问；Postgres 只保存业务元数据、对象键、文件类型和大小等索引信息。系统使用一个预先创建的私有 bucket，以 `templates/`、`pending-reports/`、`archive-batches/` 和 `reports/` 前缀分类；后端鉴权后签发短时下载 URL，应用启动时检查 bucket 可用但不自动创建。这个选择避免长期累积的扫描与报告文件膨胀数据库，并统一文件生命周期管理，代价是服务运行依赖 Postgres 之外的对象存储可用性，现有模板 Excel `bytea` 需要迁移。
