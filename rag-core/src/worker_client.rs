use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use thiserror::Error;
use tokio::process::Command;
use tokio::time::timeout;

use crate::db::models::ParseTask;
use crate::db::repository::BoxFuture;

const MAX_STDERR_CHARS: usize = 2048;

#[derive(Debug, Error)]
pub enum WorkerError {
    #[error("parser timed out after {0:?}")]
    Timeout(Duration),

    #[error("failed to spawn parser process: {0}")]
    Spawn(#[from] std::io::Error),

    #[error("parser exited with status {code}: {stderr}")]
    NonZeroExit { code: i32, stderr: String },

    #[error("parser process terminated by signal")]
    Signaled,

    #[error("parser did not produce expected output file at {0}")]
    MissingOutput(PathBuf),
}

pub trait ParserRunner: Send + Sync + 'static {
    fn run_parse<'a>(&'a self, task: &'a ParseTask) -> BoxFuture<'a, Result<(), WorkerError>>;
}

#[derive(Debug, Clone)]
pub struct SubprocessParserRunner {
    python_bin: String,
    worker_script: PathBuf,
    parser_project_dir: Option<PathBuf>,
    timeout: Duration,
}

impl SubprocessParserRunner {
    pub fn new(
        python_bin: String,
        worker_script: PathBuf,
        parser_project_dir: Option<PathBuf>,
        timeout: Duration,
    ) -> Self {
        Self {
            python_bin,
            worker_script,
            parser_project_dir,
            timeout,
        }
    }

    fn build_command(&self, task: &ParseTask) -> Command {
        let mut cmd = Command::new(&self.python_bin);

        // When using `uv`, run inside the parser project environment cleanly.
        if self.python_bin.ends_with("uv") {
            cmd.arg("run");
            if let Some(ref project_dir) = self.parser_project_dir {
                cmd.arg("--project").arg(project_dir);
            }
            cmd.arg("python");
        }

        cmd.arg(&self.worker_script)
            .arg("--input")
            .arg(&task.raw_path)
            .arg("--output")
            .arg(&task.parsed_path)
            .arg("--doc-id")
            .arg(task.doc_id.to_string())
            .arg("--filename")
            .arg(&task.source_filename)
            .arg("--sha256")
            .arg(&task.sha256)
            .env_remove("PYTHONPATH")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        cmd
    }
}

impl ParserRunner for SubprocessParserRunner {
    fn run_parse<'a>(&'a self, task: &'a ParseTask) -> BoxFuture<'a, Result<(), WorkerError>> {
        Box::pin(async move {
            let child = self.build_command(task).spawn()?;

            let output = match timeout(self.timeout, child.wait_with_output()).await {
                Ok(res) => res?,
                Err(_) => return Err(WorkerError::Timeout(self.timeout)),
            };

            if !output.status.success() {
                let raw_stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
                let stderr = truncate_chars(&raw_stderr, MAX_STDERR_CHARS);
                return match output.status.code() {
                    Some(code) => Err(WorkerError::NonZeroExit { code, stderr }),
                    None => Err(WorkerError::Signaled),
                };
            }

            if !tokio::fs::try_exists(&task.parsed_path).await.unwrap_or(false) {
                return Err(WorkerError::MissingOutput(task.parsed_path.clone()));
            }

            Ok(())
        })
    }
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let truncated: String = s.chars().take(max_chars).collect();
    format!("{truncated}...[truncated]")
}
