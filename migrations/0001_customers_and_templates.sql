CREATE TABLE customers (
    id BIGSERIAL PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    created_at BIGINT NOT NULL DEFAULT extract(epoch from now())::bigint
);

CREATE TABLE product_models (
    id BIGSERIAL PRIMARY KEY,
    customer_id BIGINT NOT NULL REFERENCES customers(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    created_at BIGINT NOT NULL DEFAULT extract(epoch from now())::bigint,
    UNIQUE (customer_id, name)
);

CREATE TABLE report_templates (
    id BIGSERIAL PRIMARY KEY,
    customer_id BIGINT NOT NULL REFERENCES customers(id) ON DELETE RESTRICT,
    product_model_id BIGINT REFERENCES product_models(id) ON DELETE SET NULL,
    version INT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('pending', 'active')),
    filename TEXT NOT NULL,
    file BYTEA NOT NULL,
    created_at BIGINT NOT NULL DEFAULT extract(epoch from now())::bigint,
    UNIQUE (customer_id, version)
);
