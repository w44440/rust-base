-- 产品型号名称的规范化键是全局唯一的；展示名称保留首次确认时的写法。
ALTER TABLE product_models ADD COLUMN normalized_name TEXT;
UPDATE product_models
SET normalized_name = lower(regexp_replace(btrim(name), '\s+', ' ', 'g'));

DO $$
BEGIN
    IF EXISTS (
        SELECT normalized_name FROM product_models
        GROUP BY normalized_name HAVING count(DISTINCT customer_id) > 1
    ) THEN
        RAISE EXCEPTION '无法自动迁移：同一产品型号已属于多个客户，请先人工合并';
    END IF;
END $$;

-- 旧模型按首次出现的记录合并，模板引用转移到保留的模型。
WITH duplicates AS (
    SELECT id, first_value(id) OVER (
        PARTITION BY normalized_name ORDER BY id
    ) AS keep_id
    FROM product_models
)
UPDATE report_templates t
SET product_model_id = d.keep_id
FROM duplicates d
WHERE t.product_model_id = d.id AND d.id <> d.keep_id;

DELETE FROM product_models p
WHERE EXISTS (
    SELECT 1 FROM product_models first
    WHERE first.normalized_name = p.normalized_name AND first.id < p.id
);

ALTER TABLE product_models ALTER COLUMN normalized_name SET NOT NULL;
ALTER TABLE product_models DROP CONSTRAINT product_models_customer_id_name_key;
ALTER TABLE product_models ADD CONSTRAINT product_models_normalized_name_key UNIQUE (normalized_name);

ALTER TABLE report_templates ALTER COLUMN version DROP NOT NULL;
ALTER TABLE report_templates DROP CONSTRAINT report_templates_customer_id_version_key;
ALTER TABLE report_templates DROP CONSTRAINT report_templates_status_check;
ALTER TABLE report_templates ADD CONSTRAINT report_templates_status_check
    CHECK (status IN ('pending', 'active', 'superseded'));

CREATE UNIQUE INDEX report_templates_one_active_per_model
    ON report_templates (product_model_id)
    WHERE status = 'active';

-- 版本号按产品型号递增；同一型号的正式版本号不可重复。
CREATE UNIQUE INDEX report_templates_model_version_key
    ON report_templates (product_model_id, version)
    WHERE product_model_id IS NOT NULL AND version IS NOT NULL;

ALTER TABLE product_models ADD CONSTRAINT product_models_customer_id_id_key
    UNIQUE (customer_id, id);
ALTER TABLE report_templates ADD CONSTRAINT report_templates_customer_model_fkey
    FOREIGN KEY (customer_id, product_model_id)
    REFERENCES product_models (customer_id, id);
