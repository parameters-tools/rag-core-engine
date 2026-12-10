ALTER TABLE documents
    ADD COLUMN IF NOT EXISTS collection_id TEXT NOT NULL DEFAULT 'default',
    ADD COLUMN IF NOT EXISTS file_size_bytes BIGINT NOT NULL DEFAULT 0;

ALTER TABLE documents
    DROP CONSTRAINT IF EXISTS documents_sha256_key;

CREATE UNIQUE INDEX IF NOT EXISTS idx_documents_sha256_collection
    ON documents(sha256, collection_id);

CREATE INDEX IF NOT EXISTS idx_documents_collection_id
    ON documents(collection_id);
