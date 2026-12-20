mod audit;
mod config;
mod health;
mod migrations;
mod models;
mod obsidian_writer;
mod openclaw;
mod postgres_reader;
mod redis_reader;
mod routes;
mod summary_builder;
mod websocket_hub;

use audit::AuditService;
use config::Config;
use metrics_exporter_prometheus::PrometheusBuilder;
use models::{AppError, Task};
use obsidian_writer::ObsidianWriter;
use openclaw::OpenClawReader;
use postgres_reader::PostgresReader;
use redis::AsyncCommands;
use redis_reader::RedisReader;
use routes::{create_routes, AppState};
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::Arc;
use summary_builder::SummaryBuilder;
use tokio::time::{self, Duration};
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt, EnvFilter};
use websocket_hub::WsHub;

struct TaskPriorityOrchestrator {
    postgres_reader: PostgresReader,
    ws_hub: websocket_hub::WsHub,
}

impl TaskPriorityOrchestrator {
    fn new(postgres_reader: PostgresReader, ws_hub: websocket_hub::WsHub) -> Self {
        Self {
            postgres_reader,
            ws_hub,
        }
    }

    async fn run(&self) {
        let mut interval = tokio::time::interval(Duration::from_secs(60));
        loop {
            interval.tick().await;
            if let Err(e) = self.orchestrate().await {
                tracing::error!("Orchestration loop error: {}", e);
            }
        }
    }

    async fn orchestrate(&self) -> Result<(), AppError> {
        // 1. Fetch pending tasks sorted by priority and age
        let tasks = sqlx::query_as::<_, Task>(
            "SELECT *
             FROM tasks
             WHERE status = 'pending'
             ORDER BY
                CASE
                    WHEN priority = 'critical' THEN 0
                    WHEN priority = 'high' THEN 1
                    WHEN priority = 'normal' THEN 2
                    WHEN priority = 'low' THEN 3
                    ELSE 4
                END ASC,
                created_at ASC
             LIMIT 10",
        )
        .fetch_all(&self.postgres_reader.pool())
        .await
        .map_err(|e| AppError::Database(e.to_string()))?;

        if tasks.is_empty() {
            return Ok(());
        }

        // 2. Broadcast a "priority nudge" to the WebSocket hub
        // Agents or the dashboard can listen for this to know what to work on next
        let nudge = serde_json::json!({
            "event_type": "priority_nudge",
            "top_tasks": tasks.iter().map(|t| serde_json::json!({
                "id": t.id,
                "title": t.title,
                "priority": t.priority,
                "target": t.owner_agent
            })).collect::<Vec<_>>(),
            "timestamp": chrono::Utc::now()
        });

        self.ws_hub.broadcast(nudge);
        Ok(())
    }
}

#[tokio::main]
async fn main() {
    // Load configuration
    dotenvy::dotenv().ok();
    let config = Arc::new(Config::from_env());

    // Initialize logging
    let env_filter = EnvFilter::new(&config.log_level);
    let log_path = &config.backend_log_path;
    let file_appender = tracing_appender::rolling::daily(
        log_path
            .parent()
            .unwrap_or_else(|| std::path::Path::new(".")),
        log_path
            .file_name()
            .expect("BACKEND_LOG_PATH must include a filename"),
    );
    let (non_blocking, _file_guard) = tracing_appender::non_blocking(file_appender);

    tracing_subscriber::registry()
        .with(env_filter)
        .with(tracing_subscriber::fmt::layer().compact())
        .with(
            tracing_subscriber::fmt::layer()
                .json()
                .with_writer(non_blocking),
        )
        .init();

    let prometheus_handle = PrometheusBuilder::new()
        .install_recorder()
        .expect("failed to install prometheus recorder");

    tracing::info!("starting council-backend");
    tracing::info!(
        "config: app_port={}, timezone={}, openclaw_state_path={}",
        config.app_port,
        config.timezone,
        config.openclaw_state_path.display()
    );

    // Connect to Redis
    let redis_client = match redis::Client::open(config.redis_url.clone()) {
        Ok(client) => {
            tracing::info!("Successfully created Redis client");
            client
        }
        Err(e) => {
            tracing::error!("Failed to create Redis client: {}", e);
            panic!("Cannot start without Redis connection");
        }
    };

    let redis_manager = match redis_client.get_connection_manager().await {
        Ok(manager) => {
            tracing::info!("Successfully connected to Redis");
            manager
        }
        Err(e) => {
            tracing::error!("Failed to connect to Redis: {}", e);
            panic!("Cannot start without Redis connection");
        }
    };

    // Initialize PostgreSQL
    let pg_pool = PgPoolOptions::new()
        .max_connections(10)
        .connect(&config.database_url)
        .await
        .expect("Failed to connect to PostgreSQL");

    // Run migrations
    migrations::run(&pg_pool)
        .await
        .expect("Failed to run database migrations");

    tracing::info!("PostgreSQL database connected and migrations applied");

    // Create domain readers
    let redis_reader = RedisReader::new(redis_manager.clone(), config.heartbeat_ttl);
    let postgres_reader = PostgresReader::new(pg_pool.clone());
    let summary_builder = SummaryBuilder::new(redis_reader.clone(), postgres_reader.clone());
    let openclaw_reader = OpenClawReader::new(config.openclaw_state_path.clone());
    let ws_hub = WsHub::new();
    let (audit_service, audit_worker) =
        AuditService::new(pg_pool.clone(), redis_manager.clone(), ws_hub.clone());
    let obsidian_writer = ObsidianWriter::new(config.vault_path.clone(), &config.vault_name);

    // Create app state
    let state = AppState {
        config: config.clone(),
        http: reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("HTTP client"),
        redis_reader,
        postgres_reader,
        summary_builder,
        openclaw_reader,
        audit_service,
        obsidian_writer,
        ws_hub,
        prometheus_handle,
    };

    state
        .audit_service
        .log(
            Some("system-bootstrap"),
            Some("system"),
            models::AuditOperation::AgentStatusSet,
            Some("stack"),
            Some("bootstrap"),
            true,
            Some("success"),
            Some("Stack boot completed; dashboard runtime caches are being initialized"),
            Some(serde_json::json!({
                "event_type": "stack_boot",
                "timezone": config.timezone,
            })),
        )
        .await;

    if let Err(err) = refresh_dashboard_cache(&state).await {
        tracing::warn!("failed to warm dashboard cache on boot: {}", err);
    }

    let cache_state = state.clone();
    let cache_worker = tokio::spawn(async move {
        let mut interval = time::interval(Duration::from_secs(30));
        interval.tick().await;

        loop {
            interval.tick().await;
            if let Err(err) = refresh_dashboard_cache(&cache_state).await {
                tracing::warn!("dashboard cache refresh failed: {}", err);
            }
        }
    });

    // Create router
    let router = create_routes(state.clone());

    // Start priority orchestrator
    let orchestrator =
        TaskPriorityOrchestrator::new(state.postgres_reader.clone(), state.ws_hub.clone());
    let priority_worker = tokio::spawn(async move {
        orchestrator.run().await;
    });

    // Start server
    let addr = SocketAddr::from(([0, 0, 0, 0], config.app_port));
    tracing::info!("backend listening on {}", addr);

    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .expect("failed to bind backend listener");

    let result = axum::serve(listener, router)
        .with_graceful_shutdown(shutdown_signal())
        .await;
    cache_worker.abort();
    priority_worker.abort();
    drop(state);
    // Dropping the last sender closes the channel after all queued events are consumed.
    audit_worker.await.expect("audit worker failed");
    tracing::info!("audit queue drained");
    result.expect("backend server error");
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut term = signal(SignalKind::terminate()).expect("install SIGTERM handler");
        tokio::select! {
            _ = term.recv() => {},
            _ = tokio::signal::ctrl_c() => {},
        }
    }
    #[cfg(not(unix))]
    tokio::signal::ctrl_c()
        .await
        .expect("install Ctrl-C handler");
    tracing::info!("stopping HTTP server");
}

pub(crate) async fn refresh_dashboard_cache(state: &AppState) -> Result<(), String> {
    let mut conn = state.redis_reader.connection_manager();
    let previous_openclaw_status = state
        .redis_reader
        .get_openclaw_status()
        .await
        .ok()
        .flatten();

    let openclaw_status = state
        .openclaw_reader
        .read_status()
        .await
        .map_err(|e| e.to_string())?;
    let inserted_snapshot = state
        .postgres_reader
        .persist_openclaw_snapshot(&openclaw_status)
        .await
        .map_err(|e| e.to_string())?;
    conn.set::<_, _, ()>(
        "dash:openclaw:status",
        serde_json::to_string(&openclaw_status).map_err(|e| e.to_string())?,
    )
    .await
    .map_err(|e| e.to_string())?;

    let should_broadcast_snapshot = previous_openclaw_status
        .as_ref()
        .map(|previous| previous.snapshot_fingerprint != openclaw_status.snapshot_fingerprint)
        .unwrap_or(inserted_snapshot);
    if should_broadcast_snapshot {
        state.ws_hub.broadcast(serde_json::json!({
            "event_type": "openclaw_snapshot_updated",
            "snapshot_fingerprint": openclaw_status.snapshot_fingerprint,
            "status": openclaw_status.status,
            "issues_count": openclaw_status.issues.len(),
            "invalid_model_ref_count": openclaw_status.invalid_model_refs.len(),
        }));
    }

    Ok(())
}
