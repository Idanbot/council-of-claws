use super::*;

pub(super) async fn health_handler(State(_state): State<Arc<AppState>>) -> Json<HealthResponse> {
    Json(service_health::get_backend_health())
}

pub(super) async fn health_services_handler(
    State(state): State<Arc<AppState>>,
) -> Json<serde_json::Value> {
    let redis_conn = state.redis_reader.connection_manager();
    let postgres_pool = state.postgres_reader.pool();

    let redis = service_health::check_redis(&redis_conn).await;
    let postgres = service_health::check_postgres(&postgres_pool).await;

    let services = vec![
        serde_json::json!({"name": "backend", "status": "healthy"}),
        serde_json::json!({"name": redis.name, "status": redis.status, "message": redis.message}),
        serde_json::json!({"name": postgres.name, "status": postgres.status, "message": postgres.message}),
    ];

    Json(json!({"services": services, "timestamp": chrono::Utc::now()}))
}

pub(super) async fn overview_handler(
    State(state): State<Arc<AppState>>,
) -> Result<Json<Overview>, AppError> {
    state.summary_builder.build_overview().await.map(Json)
}

pub(super) async fn overview_system_handler(
    State(state): State<Arc<AppState>>,
) -> Result<Json<SystemHealth>, AppError> {
    state
        .summary_builder
        .build_overview()
        .await
        .map(|overview| Json(overview.system_health))
}

pub(super) async fn events_handler(
    State(state): State<Arc<AppState>>,
) -> Result<Json<Vec<DashboardEvent>>, AppError> {
    state
        .redis_reader
        .get_recent_events()
        .await
        .map(Json)
        .map_err(AppError::Redis)
}

pub(super) async fn diagnostics_report_handler(
    State(state): State<Arc<AppState>>,
) -> Result<Json<DiagnosticsReport>, AppError> {
    let mut checks = Vec::new();

    let started = std::time::Instant::now();
    let backend_health = service_health::get_backend_health();
    checks.push(DiagnosticsCheck {
        name: "backend".to_string(),
        status: backend_health.status.clone(),
        info: "Backend router active".to_string(),
        duration_ms: started.elapsed().as_millis() as i64,
    });

    let started = std::time::Instant::now();
    let redis_health = service_health::check_redis(&state.redis_reader.connection_manager()).await;
    checks.push(DiagnosticsCheck {
        name: redis_health.name,
        status: service_health::health_status_label(&redis_health.status).to_string(),
        info: redis_health
            .message
            .unwrap_or_else(|| "Redis check completed".to_string()),
        duration_ms: started.elapsed().as_millis() as i64,
    });

    let started = std::time::Instant::now();
    let postgres_health = service_health::check_postgres(&state.postgres_reader.pool()).await;
    checks.push(DiagnosticsCheck {
        name: postgres_health.name,
        status: service_health::health_status_label(&postgres_health.status).to_string(),
        info: postgres_health
            .message
            .unwrap_or_else(|| "PostgreSQL check completed".to_string()),
        duration_ms: started.elapsed().as_millis() as i64,
    });

    let started = std::time::Instant::now();
    let audit_count = state
        .postgres_reader
        .get_audit_events(5)
        .await
        .map(|items| items.len())
        .unwrap_or(0);
    checks.push(DiagnosticsCheck {
        name: "audit-log".to_string(),
        status: if audit_count > 0 {
            "healthy"
        } else {
            "degraded"
        }
        .to_string(),
        info: if audit_count > 0 {
            format!("{audit_count} recent audit events available")
        } else {
            "No durable audit events recorded yet".to_string()
        },
        duration_ms: started.elapsed().as_millis() as i64,
    });

    let started = std::time::Instant::now();
    let live_agents = state
        .redis_reader
        .get_agents_status()
        .await
        .unwrap_or_default();
    let openclaw_status = openclaw_status_for_state(&state).await?;
    let configured_agents_count = openclaw_status.configured_agents.len();
    let reporting_agents = live_agents.len();
    let telemetry_status = if reporting_agents > 0 || configured_agents_count > 0 {
        "healthy"
    } else {
        "degraded"
    };

    checks.push(DiagnosticsCheck {
        name: "agent-telemetry".to_string(),
        status: telemetry_status.to_string(),
        info: if reporting_agents > 0 {
            format!("{reporting_agents} live agents reporting heartbeats")
        } else if configured_agents_count > 0 {
            format!("{configured_agents_count} configured agents available; waiting for live heartbeats")
        } else {
            "No live agent heartbeats in Redis; dashboard will fall back to configured roster".to_string()
        },
        duration_ms: started.elapsed().as_millis() as i64,
    });

    let started = std::time::Instant::now();
    checks.push(DiagnosticsCheck {
        name: "openclaw-catalog".to_string(),
        status: openclaw_status.status.clone(),
        info: format!(
            "{} agents, {} providers, {} available model refs, {} invalid refs, age={}s",
            openclaw_status.configured_agents.len(),
            openclaw_status.providers.len(),
            openclaw_status.available_model_refs.len(),
            openclaw_status.invalid_model_refs.len(),
            snapshot_age_seconds(&openclaw_status)
        ),
        duration_ms: started.elapsed().as_millis() as i64,
    });

    let started = std::time::Instant::now();
    let history = state
        .postgres_reader
        .get_openclaw_snapshot_history_summary()
        .await
        .unwrap_or(OpenClawSnapshotHistorySummary {
            snapshot_count: 0,
            latest_generated_at: None,
            latest_persisted_at: None,
            latest_snapshot_fingerprint: None,
        });
    checks.push(DiagnosticsCheck {
        name: "openclaw-history".to_string(),
        status: if history.snapshot_count > 0 {
            "healthy".to_string()
        } else {
            "degraded".to_string()
        },
        info: format!(
            "{} persisted snapshots, latest={}",
            history.snapshot_count,
            history
                .latest_generated_at
                .map(|value| value.to_rfc3339())
                .unwrap_or_else(|| "none".to_string())
        ),
        duration_ms: started.elapsed().as_millis() as i64,
    });

    let started = std::time::Instant::now();
    let stream_events = state
        .redis_reader
        .get_recent_events()
        .await
        .map(|items| items.len())
        .unwrap_or(0);
    checks.push(DiagnosticsCheck {
        name: "stream-cache".to_string(),
        status: if stream_events > 0 {
            "healthy"
        } else {
            "degraded"
        }
        .to_string(),
        info: if stream_events > 0 {
            format!("{stream_events} recent stream events cached")
        } else {
            "No recent stream events cached in Redis".to_string()
        },
        duration_ms: started.elapsed().as_millis() as i64,
    });

    let overall_status = if checks.iter().any(|c| c.status == "unhealthy") {
        "degraded"
    } else if checks.iter().any(|c| c.status == "degraded") {
        "partial"
    } else {
        "healthy"
    };

    Ok(Json(DiagnosticsReport {
        generated_at: Utc::now(),
        overall_status: overall_status.to_string(),
        checks,
    }))
}

pub(super) async fn metrics_handler(State(state): State<Arc<AppState>>) -> String {
    state.prometheus_handle.render()
}

pub(super) async fn audit_list_handler(
    State(state): State<Arc<AppState>>,
) -> Result<Json<Vec<AuditEvent>>, AppError> {
    state.postgres_reader.get_audit_events(50).await.map(Json)
}
