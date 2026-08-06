CREATE TABLE template_items (
    id BIGSERIAL PRIMARY KEY,
    template_id BIGINT NOT NULL REFERENCES report_templates(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    unit TEXT,
    measuring_tool TEXT,
    value_type TEXT NOT NULL CHECK (value_type IN ('automatic', 'record_only')),
    lower_bound TEXT,
    upper_bound TEXT,
    standard_text TEXT,
    sheet_name TEXT NOT NULL,
    cell_reference TEXT NOT NULL,
    created_at BIGINT NOT NULL DEFAULT extract(epoch from now())::bigint,
    UNIQUE (template_id, sheet_name, cell_reference)
);
CREATE INDEX template_items_template_idx ON template_items (template_id, id);

CREATE TABLE template_parse_suggestions (
    template_id BIGINT PRIMARY KEY REFERENCES report_templates(id) ON DELETE CASCADE,
    status TEXT NOT NULL CHECK (status IN ('pending', 'completed', 'failed')),
    product_model TEXT,
    items JSONB NOT NULL DEFAULT '[]'::jsonb,
    source_text TEXT,
    error TEXT,
    updated_at BIGINT NOT NULL DEFAULT extract(epoch from now())::bigint
);
