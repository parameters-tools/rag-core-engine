ALTER TABLE documents
    DROP CONSTRAINT IF EXISTS documents_status_check,
    ADD CONSTRAINT documents_status_check
        CHECK (status IN ('PENDING', 'PROCESSING', 'PARSED', 'CHUNKED', 'INDEXED', 'FAILED'));

ALTER TABLE jobs
    DROP CONSTRAINT IF EXISTS jobs_status_check,
    ADD CONSTRAINT jobs_status_check
        CHECK (status IN ('PENDING', 'PROCESSING', 'PARSED', 'CHUNKED', 'INDEXED', 'FAILED'));

ALTER TABLE documents
    ADD COLUMN IF NOT EXISTS indexed_at TIMESTAMPTZ;
