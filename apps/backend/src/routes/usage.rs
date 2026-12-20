use super::*;

pub(super) async fn usage_report_handler(
    State(state): State<Arc<AppState>>,
    agent: AuthenticatedAgent,
    Json(payload): Json<ReportUsageRequest>,
) -> Result<StatusCode, AppError> {
    let agent_id = agent.id.as_str();

    let usage_id = format!("usage-{}", uuid::Uuid::new_v4());
    if payload.prompt_tokens < 0
        || payload.completion_tokens < 0
        || payload.latency_ms < 0
        || payload.estimated_cost_usd.is_some_and(|cost| cost < 0.0)
        || payload.model_name.trim().is_empty()
    {
        return Err(AppError::BadRequest("invalid usage report".into()));
    }
    let total_tokens = payload
        .prompt_tokens
        .checked_add(payload.completion_tokens)
        .ok_or_else(|| AppError::BadRequest("token count overflow".into()))?;

    // Simple cost estimation if not provided
    let cost = payload.estimated_cost_usd.unwrap_or({
        (total_tokens as f64) * 0.000002 // Default fallback cost
    });

    sqlx::query(
        "INSERT INTO model_usage (id, agent_id, model_name, prompt_tokens, completion_tokens, total_tokens, estimated_cost_usd, latency_ms, created_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, NOW())"
    )
    .bind(usage_id)
    .bind(agent_id)
    .bind(payload.model_name)
    .bind(payload.prompt_tokens)
    .bind(payload.completion_tokens)
    .bind(total_tokens)
    .bind(cost)
    .bind(payload.latency_ms)
    .execute(&state.postgres_reader.pool())
    .await
    .map_err(|e| AppError::Database(e.to_string()))?;

    state
        .ws_hub
        .broadcast(json!({"event_type":"usage_updated"}));
    Ok(StatusCode::CREATED)
}

pub(super) async fn analytics_summary_handler(
    State(state): State<Arc<AppState>>,
) -> Result<Json<AnalyticsSummary>, AppError> {
    state.postgres_reader.analytics().await.map(Json)
}

pub(super) async fn usage_summary_handler(
    State(state): State<Arc<AppState>>,
) -> Result<Json<UsageSummary>, AppError> {
    state.summary_builder.build_usage_summary().await.map(Json)
}

pub(super) async fn usage_agents_handler(
    State(state): State<Arc<AppState>>,
) -> Result<Json<Vec<UsageByAgent>>, AppError> {
    state.postgres_reader.usage_by_agent().await.map(Json)
}

pub(super) async fn usage_models_handler(
    State(state): State<Arc<AppState>>,
) -> Result<Json<Vec<UsageByModel>>, AppError> {
    state.postgres_reader.usage_by_model().await.map(Json)
}
