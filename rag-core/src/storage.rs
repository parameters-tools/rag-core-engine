use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use tokio::fs::{self, File};
use tokio::io::{AsyncWriteExt, BufWriter};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct StorageLayout {
    pub raw_dir: PathBuf,
    pub parsed_dir: PathBuf,
    pub chunks_dir: PathBuf,
}

impl StorageLayout {
    pub fn new(root: impl AsRef<Path>) -> Self {
        let root = root.as_ref();
        Self {
            raw_dir: root.join("raw"),
            parsed_dir: root.join("parsed"),
            chunks_dir: root.join("chunks"),
        }
    }

    pub async fn ensure_dirs(&self) -> std::io::Result<()> {
        fs::create_dir_all(&self.raw_dir).await?;
        fs::create_dir_all(&self.parsed_dir).await?;
        fs::create_dir_all(&self.chunks_dir).await?;
        Ok(())
    }

    pub fn temp_raw_path(&self, upload_id: Uuid) -> PathBuf {
        self.raw_dir.join(format!(".tmp-{upload_id}"))
    }

    pub fn final_raw_path(&self, doc_id: Uuid, source_filename: &str) -> PathBuf {
        let ext = Path::new(source_filename)
            .extension()
            .and_then(|s| s.to_str())
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty() && s.len() <= 16 && s.chars().all(|c| c.is_ascii_alphanumeric()))
            .map(|s| format!(".{s}"))
            .unwrap_or_default();

        self.raw_dir.join(format!("{doc_id}{ext}"))
    }

    pub fn parsed_path(&self, doc_id: Uuid) -> PathBuf {
        self.parsed_dir.join(format!("{doc_id}.json"))
    }

    pub fn chunks_path(&self, doc_id: Uuid) -> PathBuf {
        self.chunks_dir.join(format!("{doc_id}.json"))
    }
}

#[derive(Debug, Clone)]
pub struct StreamedFile {
    pub temp_path: PathBuf,
    pub sha256: String,
    pub size_bytes: u64,
}

/// Streams incoming byte chunks directly to disk while computing SHA-256
/// incrementally so large files never reside in RAM.
pub struct StreamingFileWriter {
    temp_path: PathBuf,
    writer: BufWriter<File>,
    hasher: Sha256,
    size_bytes: u64,
}

impl StreamingFileWriter {
    pub async fn create(temp_path: PathBuf) -> std::io::Result<Self> {
        let file = File::create(&temp_path).await?;
        Ok(Self {
            temp_path,
            writer: BufWriter::with_capacity(64 * 1024, file),
            hasher: Sha256::new(),
            size_bytes: 0,
        })
    }

    pub async fn write_chunk(&mut self, chunk: &[u8]) -> std::io::Result<()> {
        self.hasher.update(chunk);
        self.writer.write_all(chunk).await?;
        self.size_bytes += chunk.len() as u64;
        Ok(())
    }

    pub async fn finish(mut self) -> std::io::Result<StreamedFile> {
        self.writer.flush().await?;
        self.writer.get_ref().sync_data().await?;
        let digest = self.hasher.finalize();
        Ok(StreamedFile {
            temp_path: self.temp_path,
            sha256: hex::encode(digest),
            size_bytes: self.size_bytes,
        })
    }
}

pub async fn promote_temp_file(temp_path: &Path, final_path: &Path) -> std::io::Result<()> {
    fs::rename(temp_path, final_path).await
}

pub async fn remove_if_exists(path: &Path) {
    let _ = fs::remove_file(path).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::Digest;

    #[tokio::test]
    async fn streams_chunks_to_disk_and_computes_exact_sha256() {
        let dir = tempfile::tempdir().expect("tempdir");
        let layout = StorageLayout::new(dir.path());
        layout.ensure_dirs().await.expect("ensure_dirs");

        let tmp = layout.temp_raw_path(Uuid::new_v4());
        let mut writer = StreamingFileWriter::create(tmp.clone()).await.expect("create");
        writer.write_chunk(b"hello ").await.expect("chunk1");
        writer.write_chunk(b"world").await.expect("chunk2");
        let streamed = writer.finish().await.expect("finish");

        let expected = hex::encode(Sha256::digest(b"hello world"));
        assert_eq!(streamed.sha256, expected);
        assert_eq!(streamed.size_bytes, 11);

        let final_path = layout.final_raw_path(Uuid::new_v4(), "Report.PDF");
        assert!(final_path.to_string_lossy().ends_with(".pdf"));
        promote_temp_file(&streamed.temp_path, &final_path)
            .await
            .expect("promote");
        let on_disk = tokio::fs::read(&final_path).await.expect("read");
        assert_eq!(on_disk, b"hello world");
    }
}
