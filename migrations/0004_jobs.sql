-- Postgres 持久化异步任务表：模板解析与归档 OCR 的后端 worker 队列。
-- 多实例通过 FOR UPDATE SKIP LOCKED 领取；processing 且租约过期视为崩溃，可被重新领取。
CREATE TABLE jobs (
    id BIGSERIAL PRIMARY KEY,
    kind TEXT NOT NULL,
    payload JSONB NOT NULL,
    dedupe_key TEXT,
    status TEXT NOT NULL DEFAULT 'pending'
        CHECK (status IN ('pending', 'processing', 'awaiting_confirmation', 'failed', 'completed')),
    attempts INT NOT NULL DEFAULT 0,
    max_attempts INT NOT NULL DEFAULT 5,
    run_at BIGINT NOT NULL DEFAULT extract(epoch from now())::bigint,
    lease_owner TEXT,
    lease_until BIGINT,
    last_error TEXT,
    created_at BIGINT NOT NULL DEFAULT extract(epoch from now())::bigint,
    updated_at BIGINT NOT NULL DEFAULT extract(epoch from now())::bigint
);

CREATE INDEX jobs_claim_idx ON jobs (status, run_at);
CREATE UNIQUE INDEX jobs_kind_dedupe_key
    ON jobs (kind, dedupe_key) WHERE dedupe_key IS NOT NULL;
