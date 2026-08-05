-- 模板 Excel 原件迁往对象存储：数据库只保留对象键与文件元数据。
-- file 列放宽为可空，存量字节由应用启动时的数据迁移搬入对象存储后清空；
-- 待全部部署完成搬迁后，再由后续迁移删除 file 列并把 object_key 设为 NOT NULL。
ALTER TABLE report_templates
    ADD COLUMN object_key TEXT,
    ADD COLUMN media_type TEXT,
    ADD COLUMN size_bytes BIGINT,
    ADD COLUMN checksum_sha256 TEXT,
    ALTER COLUMN file DROP NOT NULL;

CREATE UNIQUE INDEX report_templates_object_key_key ON report_templates (object_key);
