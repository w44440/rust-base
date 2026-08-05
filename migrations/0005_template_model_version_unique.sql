-- 同一产品型号的正式版本号不可重复；待确认模板没有正式版本号，不参与约束。
CREATE UNIQUE INDEX report_templates_model_version_key
    ON report_templates (product_model_id, version)
    WHERE product_model_id IS NOT NULL AND version IS NOT NULL;
