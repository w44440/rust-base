ALTER TABLE template_candidates
    ADD COLUMN product_model_id BIGINT REFERENCES product_models(id) ON DELETE SET NULL;

ALTER TABLE template_candidates
    DROP COLUMN product_model;
