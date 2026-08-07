CREATE TABLE template_workbooks (
    id BIGSERIAL PRIMARY KEY,
    customer_id BIGINT NOT NULL REFERENCES customers(id) ON DELETE RESTRICT,
    filename TEXT NOT NULL,
    media_type TEXT NOT NULL,
    size_bytes BIGINT NOT NULL,
    checksum_sha256 TEXT NOT NULL,
    object_key TEXT NOT NULL UNIQUE,
    created_at BIGINT NOT NULL DEFAULT extract(epoch from now())::bigint
);

CREATE TABLE template_candidates (
    id BIGSERIAL PRIMARY KEY,
    workbook_id BIGINT NOT NULL REFERENCES template_workbooks(id) ON DELETE CASCADE,
    customer_id BIGINT NOT NULL REFERENCES customers(id) ON DELETE RESTRICT,
    sheet_name TEXT NOT NULL,
    ordinal INT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('pending', 'processing', 'completed', 'failed')),
    error TEXT,
    product_model_hint TEXT,
    template_id BIGINT REFERENCES report_templates(id) ON DELETE SET NULL,
    filename TEXT NOT NULL,
    media_type TEXT NOT NULL,
    size_bytes BIGINT NOT NULL,
    checksum_sha256 TEXT NOT NULL,
    object_key TEXT NOT NULL UNIQUE,
    UNIQUE (workbook_id, sheet_name)
);
CREATE INDEX template_candidates_workbook_idx ON template_candidates(workbook_id, ordinal);
