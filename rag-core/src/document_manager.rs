use std::io::ErrorKind;
use std::path::Path;
use std::sync::Arc;

use anyhow::Result;
use tokio::fs;
use uuid::Uuid;

use crate::db::PgRepository;
use crate::indexer::VectorStore;
use crate::storage::StorageLayout;

#[derive(Clone)]
pub struct DocumentManager {
    repo: PgRepository,
    vector_store: Arc<dyn VectorStore>,
    storage: Arc<StorageLayout>,
}

impl DocumentManager {
    pub fn new(
        repo: PgRepository,
        vector_store: Arc<dyn VectorStore>,
        storage: Arc<StorageLayout>,
    ) -> Self {
        Self {
            repo,
            vector_store,
            storage,
        }
    }

    /// Cascading delete:
    /// 1. Delete matching points in Qdrant where `doc_id == {doc_id}`.
    /// 2. Delete DB rows (`jobs` + `documents`) in a transaction.
    /// 3. Remove local raw, parsed, and chunk artifacts (ignoring NotFound).
    pub async fn delete_document(&self, doc_id: Uuid) -> Result<bool> {
        let Some(raw_path) = self.repo.delete_document_records(doc_id).await? else {
            return Ok(false);
        };

        self.vector_store.delete_document_points(doc_id).await?;

        remove_ignoring_not_found(Path::new(&raw_path)).await?;
        remove_ignoring_not_found(&self.storage.parsed_path(doc_id)).await?;
        remove_ignoring_not_found(&self.storage.chunks_path(doc_id)).await?;

        Ok(true)
    }
}

async fn remove_ignoring_not_found(path: &Path) -> std::io::Result<()> {
    match fs::remove_file(path).await {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}
