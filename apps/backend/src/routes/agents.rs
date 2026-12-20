use super::*;

pub(super) async fn agent_logs_handler(
    State(state): State<Arc<AppState>>,
    agent: AuthenticatedAgent,
    Json(payload): Json<LogRequest>,
) -> Result<StatusCode, AppError> {
    let agent_id = agent.id.as_str();

    let event = LogEvent {
        agent_id: agent_id.to_string(),
        level: payload.level,
        message: payload.message,
        target: payload.target,
        timestamp: Utc::now(),
        metadata: payload.metadata,
    };

    // Broadcast to WebSocket hub
    let ws_msg = json!({
        "event_type": "log",
        "agent_id": event.agent_id,
        "level": event.level,
        "message": event.message,
        "target": event.target,
        "timestamp": event.timestamp,
        "metadata": event.metadata,
    });
    state.ws_hub.broadcast(ws_msg);

    Ok(StatusCode::ACCEPTED)
}

pub(super) async fn notify_telegram_handler(
    State(state): State<Arc<AppState>>,
    agent: AuthenticatedAgent,
    Json(payload): Json<TelegramRequest>,
) -> Result<StatusCode, AppError> {
    let token = state
        .config
        .telegram_bot_token
        .as_ref()
        .ok_or_else(|| AppError::Internal("missing Telegram bot token".into()))?;
    let chat_id = state
        .config
        .telegram_chat_id
        .as_ref()
        .ok_or_else(|| AppError::Internal("missing Telegram chat ID".into()))?;
    let msg = format!(
        "<b>Agent @{} says:</b>\n{}",
        escape_html(&agent.id),
        escape_html(&payload.message)
    );
    let response = state
        .http
        .post(format!("https://api.telegram.org/bot{token}/sendMessage"))
        .json(&json!({"chat_id": chat_id, "text": msg, "parse_mode": "HTML"}))
        .send()
        .await
        .map_err(|e| AppError::Internal(e.without_url().to_string()))?;
    if !response.status().is_success() {
        return Err(AppError::Internal(format!(
            "Telegram returned {}",
            response.status()
        )));
    }
    Ok(StatusCode::OK)
}

fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

pub(super) async fn agents_list_handler(
    State(state): State<Arc<AppState>>,
) -> Result<Json<Vec<Agent>>, AppError> {
    let agents = state
        .redis_reader
        .get_agents_status()
        .await
        .map_err(AppError::Redis)?;

    Ok(Json(
        agents
            .into_iter()
            .filter(|agent| agent.last_heartbeat_ts > 0)
            .collect(),
    ))
}

pub(super) async fn agents_configured_handler(
    State(state): State<Arc<AppState>>,
) -> Result<Json<Vec<ConfiguredAgent>>, AppError> {
    configured_agents_for_state(&state).await.map(Json)
}

pub(super) async fn agents_status_handler(
    State(state): State<Arc<AppState>>,
) -> Result<Json<AgentsStatusReport>, AppError> {
    let configured = configured_agents_for_state(&state).await?;
    let live_agents = state
        .redis_reader
        .all_heartbeats()
        .await
        .map_err(AppError::Redis)?;
    let report = build_agents_status_report(&configured, &live_agents, state.config.heartbeat_ttl);
    Ok(Json(report))
}

pub(super) async fn agents_detail_handler(
    State(state): State<Arc<AppState>>,
    Path(agent_id): Path<String>,
) -> Result<Json<serde_json::Value>, AppError> {
    let agent = state
        .redis_reader
        .get_agents_status()
        .await
        .map_err(AppError::Redis)?
        .into_iter()
        .find(|agent| agent.agent_id == agent_id && agent.last_heartbeat_ts > 0);

    if agent.is_none()
        && !sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM agents WHERE id = $1)")
            .bind(&agent_id)
            .fetch_one(&state.postgres_reader.pool())
            .await?
    {
        return Err(AppError::NotFound("agent not found".into()));
    }
    let runs = state.postgres_reader.get_agent_runs(&agent_id).await?;
    let usage = state.postgres_reader.get_model_usage(&agent_id).await?;

    Ok(Json(json!({
        "agent": agent,
        "runs": runs,
        "usage": usage
    })))
}

pub(super) async fn agent_heartbeat_handler(
    State(state): State<Arc<AppState>>,
    agent: AuthenticatedAgent,
    Json(payload): Json<HeartbeatRequest>,
) -> Result<StatusCode, AppError> {
    let agent_id = agent.id.as_str();

    // Update agent's updated_at in DB
    sqlx::query("UPDATE agents SET updated_at = NOW() WHERE id = $1")
        .bind(agent_id)
        .execute(&state.postgres_reader.pool())
        .await
        .map_err(|e| AppError::Database(e.to_string()))?;

    let configured = configured_agents_for_state(&state)
        .await?
        .into_iter()
        .find(|agent| agent.agent_id == agent_id)
        .unwrap_or(ConfiguredAgent {
            agent_id: agent_id.to_string(),
            role: agent_id.to_string(),
            primary_model: "unknown".to_string(),
            fallbacks: vec![],
            priority: TaskPriority::Normal,
        });

    let heartbeat = Agent {
        agent_id: agent.id,
        state: parse_agent_state(&payload.status),
        current_task_id: payload.current_task_id,
        priority: configured.priority,
        model: configured.primary_model,
        last_heartbeat_ts: Utc::now().timestamp(),
        elapsed_seconds: 0,
    };
    state
        .redis_reader
        .record_heartbeat(&heartbeat, &payload.status)
        .await?;
    state
        .ws_hub
        .broadcast(json!({"event_type":"heartbeat", "agent_id":heartbeat.agent_id}));
    Ok(StatusCode::OK)
}

pub(super) async fn is_known_agent(
    state: &Arc<AppState>,
    agent_id: &str,
) -> Result<bool, AppError> {
    Ok(configured_agents_for_state(state)
        .await?
        .iter()
        .any(|agent| agent.agent_id == agent_id))
}

fn parse_agent_state(status: &str) -> AgentState {
    match status {
        "working" => AgentState::Working,
        "reviewing" => AgentState::Reviewing,
        "blocked" => AgentState::Blocked,
        "completed" => AgentState::Completed,
        "failed" => AgentState::Failed,
        _ => AgentState::Idle,
    }
}

fn build_agents_status_report(
    configured: &[ConfiguredAgent],
    live_agents: &[Agent],
    ttl_seconds: i64,
) -> AgentsStatusReport {
    let now = Utc::now().timestamp();
    let live_by_id: HashMap<&str, &Agent> = live_agents
        .iter()
        .map(|agent| (agent.agent_id.as_str(), agent))
        .collect();
    let mut stale_count = 0usize;

    let agents = configured
        .iter()
        .map(|item| {
            let live = live_by_id.get(item.agent_id.as_str()).copied().cloned();
            let age = live
                .as_ref()
                .map(|agent| now.saturating_sub(agent.last_heartbeat_ts));
            let status = match age {
                Some(value) if value <= ttl_seconds => "live",
                Some(_) => {
                    stale_count += 1;
                    "stale"
                }
                None => "configured",
            }
            .to_string();

            AgentStatusSnapshot {
                configured: item.clone(),
                live,
                heartbeat_age_seconds: age,
                status,
            }
        })
        .collect::<Vec<_>>();

    AgentsStatusReport {
        generated_at: Utc::now(),
        heartbeat_ttl_seconds: ttl_seconds,
        configured_count: configured.len(),
        live_count: agents.iter().filter(|a| a.status == "live").count(),
        stale_count,
        agents,
    }
}

#[cfg(test)]
mod route_tests {
    use super::*;

    #[test]
    fn escapes_agent_input_in_telegram_html() {
        assert_eq!(escape_html("<b>A & B</b>"), "&lt;b&gt;A &amp; B&lt;/b&gt;");
    }

    #[test]
    fn builds_agent_status_report_diff() {
        let configured = vec![ConfiguredAgent {
            agent_id: "director".to_string(),
            role: "planner".to_string(),
            primary_model: "google/gemini-3.1-pro-preview".to_string(),
            fallbacks: vec![],
            priority: TaskPriority::High,
        }];
        let live = vec![Agent {
            agent_id: "director".to_string(),
            state: AgentState::Working,
            current_task_id: None,
            priority: TaskPriority::High,
            model: "google/gemini-3.1-pro-preview".to_string(),
            last_heartbeat_ts: Utc::now().timestamp(),
            elapsed_seconds: 5,
        }];
        let report = build_agents_status_report(&configured, &live, 120);

        assert_eq!(report.configured_count, 1);
        assert_eq!(report.live_count, 1);
        assert_eq!(report.agents.len(), 1);
        assert_eq!(report.agents[0].status, "live");
    }

    #[test]
    fn marks_stale_agents() {
        let configured = vec![ConfiguredAgent {
            agent_id: "intern".to_string(),
            role: "notifications".to_string(),
            primary_model: "groq/llama-3.1-8b-instant".to_string(),
            fallbacks: vec![],
            priority: TaskPriority::Low,
        }];
        let live = vec![Agent {
            agent_id: "intern".to_string(),
            state: AgentState::Idle,
            current_task_id: None,
            priority: TaskPriority::Low,
            model: "groq/llama-3.1-8b-instant".to_string(),
            last_heartbeat_ts: Utc::now().timestamp() - 9999,
            elapsed_seconds: 0,
        }];
        let report = build_agents_status_report(&configured, &live, 60);
        assert_eq!(report.stale_count, 1);
        assert_eq!(report.agents[0].status, "stale");
    }

    #[test]
    fn parse_unknown_agent_state_as_idle() {
        assert_eq!(parse_agent_state("unexpected"), AgentState::Idle);
    }
}
