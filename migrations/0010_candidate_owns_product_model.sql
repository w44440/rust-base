-- 产品型号的业务归属由模板候选持有。旧模板映射先保存在迁移表，避免
-- 无法关联到候选的历史数据在移除旧列时静默丢失。
CREATE TABLE template_model_migration_orphans (
    template_id BIGINT PRIMARY KEY,
    customer_id BIGINT NOT NULL,
    product_model_id BIGINT NOT NULL,
    migrated_at BIGINT NOT NULL DEFAULT extract(epoch from now())::bigint
);

INSERT INTO template_model_migration_orphans (template_id, customer_id, product_model_id)
SELECT t.id, t.customer_id, t.product_model_id
FROM report_templates t
WHERE t.product_model_id IS NOT NULL
  AND NOT EXISTS (
      SELECT 1 FROM template_candidates c WHERE c.template_id = t.id
  );

UPDATE template_candidates c
SET product_model_id = t.product_model_id
FROM report_templates t
WHERE c.template_id = t.id
  AND c.product_model_id IS NULL
  AND t.product_model_id IS NOT NULL;

DROP INDEX IF EXISTS report_templates_model_version_key;
DROP INDEX IF EXISTS report_templates_one_active_per_model;
ALTER TABLE report_templates DROP CONSTRAINT IF EXISTS report_templates_customer_model_fkey;
ALTER TABLE report_templates DROP COLUMN IF EXISTS product_model_id;

-- 一个候选至多对应一个报告模板；同一产品型号的版本号和当前生效状态
-- 由候选确认/生效事务在数据库锁内维护。
CREATE UNIQUE INDEX template_candidates_template_id_key
    ON template_candidates (template_id)
    WHERE template_id IS NOT NULL;
