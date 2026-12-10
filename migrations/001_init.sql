CREATE TABLE IF NOT EXISTS documents (
    doc_id UUID PRIMARY KEY,
    sha256 TEXT NOT NULL UNIQUE,
    source_filename TEXT NOT NULL,
    raw_path TEXT NOT NULL,
    parsed_path TEXT,
    status TEXT NOT NULL CHECK (status IN ('PENDING', 'PROCESSING', 'PARSED', 'FAILED')),
    error_reason TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS jobs (
    job_id UUID PRIMARY KEY,
    doc_id UUID NOT NULL REFERENCES documents(doc_id) ON DELETE CASCADE,
    status TEXT NOT NULL CHECK (status IN ('PENDING', 'PROCESSING', 'PARSED', 'FAILED')),
    error_reason TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_documents_sha256 ON documents(sha256);
CREATE INDEX IF NOT EXISTS idx_jobs_doc_id ON jobs(doc_id);
CREATE INDEX IF NOT EXISTS idx_jobs_status ON jobs(status);
