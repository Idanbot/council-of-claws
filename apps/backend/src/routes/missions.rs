use super::*;

pub(super) async fn mission_create_handler(
    State(state): State<Arc<AppState>>,
    agent: AuthenticatedAgent,
    headers: HeaderMap,
    Json(payload): Json<MissionCreateRequest>,
) -> Result<(StatusCode, Json<MissionCreateResponse>), AppError> {
    let request_id = headers
        .get("x-request-id")
        .and_then(|h| h.to_str().ok())
        .map(|s| s.to_string());

    if !agent.scope.allow_task_create {
        return Err(AppError::PermissionDenied(
            "agent scope profile does not permit mission creation".to_string(),
        ));
    }

    let result = state
        .postgres_reader
        .create_mission(&payload.title, &payload.description, &agent.id)
        .await;

    match result {
        Ok(Mission {
            id: mission_id,
            root_task_id,
            created_at,
            ..
        }) => {
            state
                .audit_service
                .log(
                    request_id.as_deref(),
                    Some(&agent.id),
                    AuditOperation::MissionCreate,
                    Some("mission"),
                    Some(&mission_id),
                    true,
                    Some("success"),
                    None,
                    Some(json!({
                        "title": payload.title,
                        "root_task_id": root_task_id
                    })),
                )
                .await;

            Ok((
                StatusCode::CREATED,
                Json(MissionCreateResponse {
                    mission_id,
                    root_task_id,
                    status: MissionStatus::Active,
                    created_at,
                    created_by_agent: agent.id,
                    title: payload.title,
                }),
            ))
        }
        Err(e) => {
            state
                .audit_service
                .log(
                    request_id.as_deref(),
                    Some(&agent.id),
                    AuditOperation::MissionCreate,
                    Some("mission"),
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

pub(super) async fn mission_close_handler(
    State(state): State<Arc<AppState>>,
    agent: AuthenticatedAgent,
    headers: HeaderMap,
    Path(mission_id): Path<String>,
    Json(payload): Json<MissionCloseRequest>,
) -> Result<Json<MissionCloseResponse>, AppError> {
    let request_id = headers
        .get("x-request-id")
        .and_then(|h| h.to_str().ok())
        .map(|s| s.to_string());

    if !agent.scope.allow_mission_close {
        return Err(AppError::PermissionDenied(
            "agent scope profile does not permit mission closure".to_string(),
        ));
    }

    let mut tx = state.postgres_reader.pool().begin().await?;
    let mission = PostgresReader::lock_active_mission(&mut tx, &mission_id).await?;
    let subtasks = PostgresReader::get_mission_subtasks(&mut tx, &mission).await?;
    if subtasks.is_empty()
        || subtasks.iter().any(|task| {
            !matches!(
                task.status,
                TaskStatus::Completed | TaskStatus::Failed | TaskStatus::Cancelled
            )
        })
    {
        return Err(AppError::Conflict(
            "MISSION_INCOMPLETE",
            "mission requires at least one subtask and all must be finished".into(),
        ));
    }
    let mission = PostgresReader::close_mission(&mut tx, &mission, &agent.id).await?;
    let closed_at = mission
        .closed_at
        .ok_or_else(|| AppError::Internal("missing closure time".into()))?;

    let failed_tasks: Vec<String> = subtasks
        .iter()
        .filter(|task| matches!(task.status, TaskStatus::Failed))
        .map(|task| task.id.clone())
        .collect();

    let warning_tasks: Vec<String> = subtasks
        .iter()
        .filter(|task| matches!(task.status, TaskStatus::Cancelled))
        .map(|task| task.id.clone())
        .collect();

    let obsidian_doc_url = state
        .obsidian_writer
        .write_mission_summary(
            &mission,
            &subtasks,
            closed_at,
            payload.notes.as_deref(),
            None,
        )
        .await
        .map_err(|err| AppError::Internal(format!("Obsidian write failed: {err}")))?;

    tx.commit().await?;
    state
        .audit_service
        .log(
            request_id.as_deref(),
            Some(&agent.id),
            AuditOperation::MissionClose,
            Some("mission"),
            Some(&mission_id),
            true,
            Some("success"),
            None,
            Some(json!({
                "obsidian_url": obsidian_doc_url,
                "subtask_count": subtasks.len()
            })),
        )
        .await;

    let completed_count = subtasks
        .iter()
        .filter(|task| matches!(task.status, TaskStatus::Completed))
        .count() as i64;

    Ok(Json(MissionCloseResponse {
        mission_id,
        status: MissionStatus::Closed,
        closed_at,
        closed_by_agent: agent.id,
        subtask_count: subtasks.len() as i64,
        subtask_complete_count: completed_count,
        obsidian_doc_url,
        summary: MissionCloseSummary {
            all_valid_end_state: true,
            failed_tasks,
            warning_tasks,
        },
    }))
}

pub(super) async fn mission_history_handler(
    State(state): State<Arc<AppState>>,
) -> Result<Json<Vec<Mission>>, AppError> {
    state.postgres_reader.get_all_missions().await.map(Json)
}
