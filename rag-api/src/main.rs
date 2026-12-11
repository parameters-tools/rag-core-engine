mod api;

use std::sync::Arc;

use anyhow::{Context, Result};
use rag_core::db::PgRepository;
use rag_core::{
    AppConfig, Chunker, DocumentManager, Generator, HybridIndexer, IngestionOrchestrator,
    Retriever, StorageLayout, SubprocessParserRunner,
};
use sqlx::postgres::PgPoolOptions;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};
use tracing_subscriber::EnvFilter;

use crate::api::{AppState, build_router};

#[tokio::main]
async fn main() -> Result<()> {
    dotenvy::dotenv().ok();

    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("rag_core_engine=info,rag_core=info")),
        )
        .init();

    let config = AppConfig::from_env()?;
    let storage = Arc::new(StorageLayout::new(&config.storage_dir));
    storage
        .ensure_dirs()
        .await
        .context("failed to initialize storage directories")?;

    let pool = PgPoolOptions::new()
        .max_connections(20)
        .connect(&config.database_url)
        .await
        .context("failed to connect to PostgreSQL")?;

    let repo = PgRepository::new(pool);
    repo.run_migrations()
        .await
        .context("failed to run database migrations")?;

    let chunker = Chunker::new(config.chunk_config.clone())
        .context("failed to initialize Block 2 BPE chunker")?;

    let indexer = HybridIndexer::from_config(config.indexer_config.clone())
        .context("failed to initialize Block 3 hybrid indexer")?;
    ensure_qdrant_with_retry(&indexer).await?;

    let doc_manager = DocumentManager::new(repo.clone(), indexer.store(), Arc::clone(&storage));

    let retriever = Retriever::from_configs(&config.indexer_config, config.retriever_config.clone())
        .context("failed to initialize Block 4 hybrid retriever")?;

    let generator = Generator::from_config(config.generator_config.clone(), retriever.clone())
        .context("failed to initialize Block 5 grounded generator")?
        .with_chunks_dir(config.storage_dir.join("chunks"));

    let runner = Arc::new(SubprocessParserRunner::new(
        config.python_bin.clone(),
        config.worker_script.clone(),
        config.parser_project_dir.clone(),
        config.worker_timeout,
    ));

    let shutdown = CancellationToken::new();
    let (orchestrator, dispatcher_handle) = IngestionOrchestrator::start(
        config.queue_capacity,
        config.max_workers,
        Arc::new(repo.clone()),
        runner,
        chunker,
        indexer,
        shutdown.clone(),
    );

    let recovered = repo
        .list_recoverable_tasks(&storage.parsed_dir, &storage.chunks_dir)
        .await
        .context("failed to query recoverable tasks")?;
    if !recovered.is_empty() {
        info!(count = recovered.len(), "re-enqueueing interrupted jobs");
        for task in recovered {
            if let Err(err) = orchestrator.try_enqueue(task) {
                warn!(error = %err, "failed to re-enqueue recovered job");
            }
        }
    }

    let state = AppState {
        repo,
        orchestrator,
        retriever,
        generator,
        doc_manager,
        storage,
        chunk_config: config.chunk_config.clone(),
        started_at: std::time::Instant::now(),
    };
    let app = build_router(state);

    let listener = TcpListener::bind(config.bind_addr)
        .await
        .with_context(|| format!("failed to bind {}", config.bind_addr))?;
    info!(addr = %config.bind_addr, max_workers = config.max_workers, "RAG core engine listening");

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal(shutdown.clone()))
        .await
        .context("HTTP server error")?;

    shutdown.cancel();
    let _ = dispatcher_handle.await;
    info!("graceful shutdown complete");
    Ok(())
}

async fn ensure_qdrant_with_retry(indexer: &HybridIndexer) -> Result<()> {
    let mut last_err = None;
    for attempt in 1..=10 {
        match indexer.ensure_collection().await {
            Ok(()) => return Ok(()),
            Err(err) => {
                warn!(attempt, error = %err, "waiting for Qdrant to become ready");
                last_err = Some(err);
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            }
        }
    }
    Err(last_err.expect("at least one attempt")).context("failed to initialize Qdrant collection")
}

async fn shutdown_signal(shutdown: CancellationToken) {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }

    info!("shutdown signal received");
    shutdown.cancel();
}
