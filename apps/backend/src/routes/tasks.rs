use super::*;

pub(super) async fn tasks_list_handler(
    State(state): State<Arc<AppState>>,
) -> Result<Json<Vec<Task>>, AppError> {
    state.postgres_reader.get_tasks(50, 0).await.map(Json)
}

pub(super) async fn tasks_detail_handler(
    State(state): State<Arc<AppState>>,
    Path(task_id): Path<String>,
) -> Result<Json<serde_json::Value>, AppError> {
    let task = state
        .postgres_reader
        .get_task(&task_id)
        .await?
        .ok_or_else(|| AppError::NotFound("Task not found".to_string()))?;

    let runs = state.postgres_reader.get_task_runs(&task_id).await?;

    Ok(Json(json!({"task": task, "runs": runs})))
}

pub(super) async fn task_create_handler(
    State(state): State<Arc<AppState>>,
    agent: AuthenticatedAgent,
    headers: HeaderMap,
    Json(payload): Json<TaskCreateRequest>,
) -> Result<(StatusCode, Json<TaskCreateResponse>), AppError> {
    let request_id = headers
        .get("x-request-id")
        .and_then(|h| h.to_str().ok())
        .map(|s| s.to_string());

    if !agent.scope.allow_task_create {
        return Err(AppError::PermissionDenied(
            "agent scope profile does not permit task creation".to_string(),
        ));
    }

    if !is_known_agent(&state, &payload.target_agent_id).await? {
        state
            .audit_service
            .log(
                request_id.as_deref(),
                Some(&agent.id),
                AuditOperation::TaskCreate,
                Some("task"),
                None,
                false,
                Some("error"),
                Some(&format!(
                    "unknown target_agent_id '{}'",
                    payload.target_agent_id
                )),
                None,
            )
            .await;

        return Err(AppError::BadRequest(format!(
            "unknown target_agent_id '{}'",
            payload.target_agent_id
        )));
    }

    match state.postgres_reader.create_task(&payload, &agent.id).await {
        Ok(task) => {
            if let Err(error) = state
                .obsidian_writer
                .write_task_summary(&task, payload.mission_id.as_deref(), None)
                .await
            {
                tracing::error!(%error, task_id = %task.id, "failed to write task summary");
            }
            let task_id = task.id;
            let created_at = task.created_at;

            state
                .audit_service
                .log(
                    request_id.as_deref(),
                    Some(&agent.id),
                    AuditOperation::TaskCreate,
                    Some("task"),
                    Some(&task_id),
                    true,
                    Some("success"),
                    None,
                    Some(json!({
                        "title": payload.title,
                        "target_agent": payload.target_agent_id,
                        "priority": payload.priority,
                        "mission_id": payload.mission_id
                    })),
                )
                .await;

            Ok((
                StatusCode::CREATED,
                Json(TaskCreateResponse {
                    task_id,
                    status: "created".to_string(),
                    assigned_to: payload.target_agent_id,
                    created_at,
                }),
            ))
        }
        Err(e) => {
            state
                .audit_service
                .log(
                    request_id.as_deref(),
                    Some(&agent.id),
                    AuditOperation::TaskCreate,
                    Some("task"),
                    None,
                    false,
                    Some("error"),
                    Some(&e.to_string()),
                    None,
                )
                .await;

            Err(e)
        }
    }
}

pub(super) async fn task_fail_handler(
    State(state): State<Arc<AppState>>,
    agent: AuthenticatedAgent,
    Path(id): Path<String>,
    Json(payload): Json<TaskFailRequest>,
) -> Result<StatusCode, AppError> {
    transition(
        &state,
        agent,
        &id,
        TaskStatus::Failed,
        AuditOperation::TaskFail,
        Some(&payload.reason),
    )
    .await
}

pub(super) async fn task_complete_handler(
    State(state): State<Arc<AppState>>,
    agent: AuthenticatedAgent,
    Path(id): Path<String>,
    Json(payload): Json<TaskCompleteRequest>,
) -> Result<StatusCode, AppError> {
    transition(
        &state,
        agent,
        &id,
        TaskStatus::Completed,
        AuditOperation::TaskComplete,
        payload.notes.as_deref(),
    )
    .await
}

pub(super) async fn task_claim_handler(
    State(state): State<Arc<AppState>>,
    agent: AuthenticatedAgent,
    Path(id): Path<String>,
) -> Result<StatusCode, AppError> {
    transition(
        &state,
        agent,
        &id,
        TaskStatus::InProgress,
        AuditOperation::TaskClaim,
        None,
    )
    .await
}

async fn transition(
    state: &AppState,
    agent: AuthenticatedAgent,
    id: &str,
    next: TaskStatus,
    operation: AuditOperation,
    notes: Option<&str>,
) -> Result<StatusCode, AppError> {
    if !agent.scope.allow_task_claim {
        return Err(AppError::PermissionDenied(
            "agent cannot work on tasks".into(),
        ));
    }
    state
        .postgres_reader
        .transition_task(id, &agent.id, next, notes)
        .await?;
    state
        .audit_service
        .log(
            None,
            Some(&agent.id),
            operation,
            Some("task"),
            Some(id),
            true,
            Some("success"),
            notes,
            None,
        )
        .await;
    Ok(StatusCode::OK)
}
