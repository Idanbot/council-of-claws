mod admin;
mod agents;
mod auth;
mod council;
mod health;
mod missions;
mod tasks;
mod usage;
mod ws;

use self::{
    admin::*, agents::*, auth::*, council::*, health::*, missions::*, tasks::*, usage::*, ws::*,
};
use crate::audit::AuditService;
use crate::config::Config;
use crate::health as service_health;
use crate::models::*;
use crate::obsidian_writer::ObsidianWriter;
use crate::openclaw::OpenClawReader;
use crate::postgres_reader::PostgresReader;
use crate::redis_reader::RedisReader;
use crate::summary_builder::SummaryBuilder;
use crate::websocket_hub::WsHub;
use axum::{
    extract::{ws::WebSocketUpgrade, Path, State},
    http::{HeaderMap, HeaderName, Method, StatusCode},
    response::Json,
    routing::{get, post},
    Router,
};
use chrono::Utc;
use metrics_exporter_prometheus::PrometheusHandle;
use serde_json::json;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tower_http::{
    cors::CorsLayer,
    request_id::{MakeRequestUuid, PropagateRequestIdLayer, SetRequestIdLayer},
    timeout::TimeoutLayer,
    trace::TraceLayer,
};

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<Config>,
    pub http: reqwest::Client,
    pub redis_reader: RedisReader,
    pub postgres_reader: PostgresReader,
    pub summary_builder: SummaryBuilder,
    pub openclaw_reader: OpenClawReader,
    pub audit_service: AuditService,
    pub obsidian_writer: ObsidianWriter,
    pub ws_hub: WsHub,
    pub prometheus_handle: PrometheusHandle,
}

pub fn create_routes(state: AppState) -> Router {
    let state = Arc::new(state);
    let request_id_header = HeaderName::from_static("x-request-id");
    let cors = CorsLayer::new()
        .allow_methods([Method::GET, Method::POST])
        .allow_headers([
            axum::http::header::CONTENT_TYPE,
            axum::http::header::AUTHORIZATION,
            HeaderName::from_static("x-agent-id"),
        ])
        .allow_origin(state.config.cors_origins.clone());

    Router::new()
        // Health endpoints
        .route("/api/health", get(health_handler))
        .route("/api/health/services", get(health_services_handler))
        // Overview endpoints
        .route("/api/overview", get(overview_handler))
        .route("/api/overview/system", get(overview_system_handler))
        // Agent endpoints
        .route("/api/agents", get(agents_list_handler))
        .route("/api/agents/configured", get(agents_configured_handler))
        .route("/api/agents/status", get(agents_status_handler))
        .route("/api/agents/{agent_id}", get(agents_detail_handler))
        .route("/api/agents/heartbeat", post(agent_heartbeat_handler))
        .route("/api/agents/logs", post(agent_logs_handler))
        // Task endpoints
        .route("/api/tasks", get(tasks_list_handler))
        .route("/api/tasks/{task_id}", get(tasks_detail_handler))
        // Internal write endpoints (agent tools)
        .route("/internal/tasks/create", post(task_create_handler))
        .route("/internal/tasks/{task_id}/claim", post(task_claim_handler))
        .route(
            "/internal/tasks/{task_id}/complete",
            post(task_complete_handler),
        )
        .route("/internal/tasks/{task_id}/fail", post(task_fail_handler))
        .route("/internal/missions", post(mission_create_handler))
        .route(
            "/internal/missions/{mission_id}/close",
            post(mission_close_handler),
        )
        // Council endpoints
        .route("/api/council", get(council_list_handler))
        .route("/api/council/{council_id}", get(council_detail_handler))
        .route("/api/council/propose", post(council_propose_handler))
        .route("/api/council/{council_id}/vote", post(council_vote_handler))
        .route(
            "/api/council/{council_id}/finalize",
            post(council_finalize_handler),
        )
        // History endpoints
        .route("/api/history/missions", get(mission_history_handler))
        .route("/api/audit", get(audit_list_handler))
        // Admin endpoints
        .route("/api/admin/rotate-secret", post(secret_rotate_handler))
        .route(
            "/api/admin/config",
            get(admin_get_config_handler).post(admin_update_config_handler),
        )
        .route(
            "/api/admin/config/reload",
            post(admin_reload_config_handler),
        )
        .route("/api/notify/telegram", post(notify_telegram_handler))
        // Usage endpoints
        .route("/api/usage", get(usage_summary_handler))
        .route("/api/usage/report", post(usage_report_handler))
        .route("/api/usage/agents", get(usage_agents_handler))
        .route("/api/usage/models", get(usage_models_handler))
        .route("/api/analytics/summary", get(analytics_summary_handler))
        // Skills endpoint
        .route("/api/skills", get(skills_list_handler))
        // Events endpoint
        .route("/api/events", get(events_handler))
        .route("/api/diagnostics/report", get(diagnostics_report_handler))
        .route("/api/models/status", get(models_status_handler))
        .route(
            "/api/admin/runtime-status",
            get(admin_runtime_status_handler),
        )
        // Metrics endpoint
        .route("/api/metrics", get(metrics_handler))
        // WebSocket stream
        .route("/ws", get(websocket_handler))
        .layer(TraceLayer::new_for_http())
        .layer(TimeoutLayer::with_status_code(
            StatusCode::REQUEST_TIMEOUT,
            Duration::from_secs(30),
        ))
        .layer(axum::middleware::from_fn(record_request))
        .layer(PropagateRequestIdLayer::new(request_id_header.clone()))
        .layer(SetRequestIdLayer::new(request_id_header, MakeRequestUuid))
        .layer(cors)
        .with_state(state)
}

async fn openclaw_status_for_state(state: &Arc<AppState>) -> Result<OpenClawStatus, AppError> {
    if let Ok(Some(status)) = state.redis_reader.get_openclaw_status().await {
        return Ok(status);
    }
    state.openclaw_reader.read_status().await
}

async fn configured_agents_for_state(
    state: &Arc<AppState>,
) -> Result<Vec<ConfiguredAgent>, AppError> {
    Ok(openclaw_status_for_state(state).await?.configured_agents)
}

fn snapshot_meta_from_status(status: &OpenClawStatus) -> OpenClawSnapshotMeta {
    OpenClawSnapshotMeta {
        schema_version: status.schema_version,
        snapshot_fingerprint: status.snapshot_fingerprint.clone(),
        status: status.status.clone(),
        generated_at: status.generated_at,
        last_success_at: status.last_success_at,
        source_mtime: status.source_mtime,
        snapshot_age_seconds: snapshot_age_seconds(status),
    }
}

fn snapshot_age_seconds(status: &OpenClawStatus) -> i64 {
    Utc::now()
        .signed_duration_since(status.generated_at)
        .num_seconds()
        .max(0)
}

async fn record_request(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let route = req
        .extensions()
        .get::<axum::extract::MatchedPath>()
        .map(|path| path.as_str().to_owned())
        .unwrap_or_else(|| "unknown".into());
    let start = std::time::Instant::now();
    let response = next.run(req).await;
    let status = response.status();
    metrics::counter!("http_requests_total", "route" => route.clone(), "status" => status.as_u16().to_string()).increment(1);
    metrics::histogram!("http_request_duration_seconds", "route" => route).record(start.elapsed());
    if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
        metrics::counter!("auth_failures_total").increment(1);
    }
    response
}
