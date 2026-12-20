use super::*;

pub(super) async fn skills_list_handler(
    State(state): State<Arc<AppState>>,
) -> Result<Json<Vec<SkillDefinition>>, AppError> {
    Ok(Json(
        tokio::task::spawn_blocking(move || {
            state
                .openclaw_reader
                .discover_skills(state.config.skills_dir.clone())
        })
        .await?,
    ))
}

pub(super) async fn admin_get_config_handler(
    _operator: Operator,
    State(state): State<Arc<AppState>>,
) -> Result<Json<AdminConfigResponse>, AppError> {
    let content = state.openclaw_reader.read_raw_config().await?;
    Ok(Json(AdminConfigResponse { content }))
}

pub(super) async fn admin_update_config_handler(
    _operator: Operator,
    State(state): State<Arc<AppState>>,
    Json(payload): Json<AdminConfigUpdate>,
) -> Result<StatusCode, AppError> {
    state
        .openclaw_reader
        .update_raw_config(payload.content)
        .await?;
    // Clear cache to force reload
    reload(&state).await
}

pub(super) async fn admin_reload_config_handler(
    _operator: Operator,
    State(state): State<Arc<AppState>>,
) -> Result<StatusCode, AppError> {
    reload(&state).await
}

async fn reload(state: &AppState) -> Result<StatusCode, AppError> {
    state.openclaw_reader.clear_cache().await;
    crate::refresh_dashboard_cache(state)
        .await
        .map_err(AppError::Internal)?;
    Ok(StatusCode::OK)
}

pub(super) async fn models_status_handler(
    State(state): State<Arc<AppState>>,
) -> Result<Json<ModelProviderStatus>, AppError> {
    let openclaw_status = openclaw_status_for_state(&state).await?;

    Ok(Json(ModelProviderStatus {
        generated_at: openclaw_status.generated_at,
        snapshot: snapshot_meta_from_status(&openclaw_status),
        providers: openclaw_status.providers.clone(),
        configured_agents: openclaw_status.configured_agents,
        available_model_refs: openclaw_status.available_model_refs,
        invalid_model_refs: openclaw_status.invalid_model_refs,
        issues: openclaw_status.issues,
    }))
}

pub(super) async fn admin_runtime_status_handler(
    _operator: Operator,
    State(state): State<Arc<AppState>>,
) -> Result<Json<AdminRuntimeStatus>, AppError> {
    let gateway_health = match tokio::time::timeout(
        std::time::Duration::from_secs(2),
        tokio::net::TcpStream::connect((
            state.config.gateway_host.as_str(),
            state.config.gateway_port,
        )),
    )
    .await
    {
        Ok(Ok(_)) => ServiceMetrics {
            status: "healthy".to_string(),
            message: Some("Gateway TCP endpoint reachable from backend container".to_string()),
        },
        Ok(Err(err)) => ServiceMetrics {
            status: "degraded".to_string(),
            message: Some(format!("Gateway connect failed: {}", err)),
        },
        Err(_) => ServiceMetrics {
            status: "degraded".to_string(),
            message: Some("Gateway connect timed out".to_string()),
        },
    };

    let backend_log_tail = tail_backend_log(&state.config.backend_log_path, 60)
        .await
        .unwrap_or_else(|e| {
            tracing::warn!("log tail unavailable: {e}");
            Vec::new()
        });
    let openclaw_status = openclaw_status_for_state(&state).await?;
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
    let notes = vec![
        format!("heartbeat_ttl_seconds={}", state.config.heartbeat_ttl),
        format!(
            "gateway_target={}:{}",
            state.config.gateway_host.as_str(),
            state.config.gateway_port
        ),
        format!(
            "backend log base path: {}",
            state.config.backend_log_path.display()
        ),
    ];

    Ok(Json(AdminRuntimeStatus {
        generated_at: openclaw_status.generated_at,
        snapshot: snapshot_meta_from_status(&openclaw_status),
        history,
        gateway: gateway_health,
        providers: openclaw_status.providers.clone(),
        backend_log_tail,
        notes,
        openclaw_source_path: openclaw_status.source_path,
        runtime_state_available: openclaw_status.runtime_state_available,
        issues: openclaw_status.issues,
    }))
}

async fn tail_backend_log(
    base: &std::path::Path,
    max_lines: usize,
) -> std::io::Result<Vec<String>> {
    use tokio::io::{AsyncReadExt, AsyncSeekExt};
    const LIMIT: u64 = 64 * 1024;
    let parent = base
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(std::path::Path::new("."));
    let prefix = format!(
        "{}.",
        base.file_name().unwrap_or_default().to_string_lossy()
    );
    let mut entries = tokio::fs::read_dir(parent).await?;
    let mut latest = None;
    while let Some(entry) = entries.next_entry().await? {
        let name = entry.file_name();
        if name
            .to_string_lossy()
            .strip_prefix(&prefix)
            .is_some_and(|suffix| chrono::NaiveDate::parse_from_str(suffix, "%Y-%m-%d").is_ok())
            && entry.file_type().await?.is_file()
        {
            latest = latest.max(Some(entry.path()));
        }
    }
    let mut file = tokio::fs::File::open(latest.as_deref().unwrap_or(base)).await?;
    let offset = file.metadata().await?.len().saturating_sub(LIMIT);
    file.seek(std::io::SeekFrom::Start(offset)).await?;
    let mut bytes = Vec::new();
    file.take(LIMIT).read_to_end(&mut bytes).await?;
    let contents = String::from_utf8_lossy(&bytes);
    let mut lines: Vec<_> = contents
        .lines()
        .rev()
        .take(max_lines)
        .map(str::to_owned)
        .collect();
    lines.reverse();
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::tail_backend_log;

    #[tokio::test]
    async fn tails_only_the_latest_daily_log() {
        let dir = tempfile::tempdir().unwrap();
        for (name, contents) in [
            ("backend.log.2026-12-01", "older\n"),
            ("backend.log.2026-12-02", "first\nsecond\nlast\n"),
            ("backend.log.old", "backup\n"),
        ] {
            tokio::fs::write(dir.path().join(name), contents)
                .await
                .unwrap();
        }
        let lines = tail_backend_log(&dir.path().join("backend.log"), 2)
            .await
            .unwrap();
        assert_eq!(lines, ["second", "last"]);
    }
}
