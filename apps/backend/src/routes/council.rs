use super::*;

pub(super) async fn council_propose_handler(
    State(state): State<Arc<AppState>>,
    agent: AuthenticatedAgent,
    Json(payload): Json<CouncilProposeRequest>,
) -> Result<Json<CouncilProposeResponse>, AppError> {
    if !agent.scope.allow_council_propose {
        return Err(AppError::PermissionDenied(
            "agent scope profile does not permit council proposal".to_string(),
        ));
    }

    let council_id = format!("council-{}", uuid::Uuid::new_v4());
    let mut tx = state.postgres_reader.pool().begin().await?;
    sqlx::query(
        "INSERT INTO council_runs (id, title, status, phase, director_agent, participants, created_at, updated_at)
         VALUES ($1, $2, 'active', 'debating', $3, $4, NOW(), NOW())"
    )
    .bind(&council_id)
    .bind(&payload.title)
    .bind(&agent.id)
    .bind(&payload.participants)
    .execute(&mut *tx)
    .await?;

    // Record initial round
    sqlx::query(
        "INSERT INTO council_rounds (id, council_id, round_number, round_type, summary, created_at)
         VALUES ($1, $2, 1, 'opening', $3, NOW())",
    )
    .bind(format!("round-{}", uuid::Uuid::new_v4()))
    .bind(&council_id)
    .bind(&payload.initial_summary)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    Ok(Json(CouncilProposeResponse {
        council_id,
        status: "active".to_string(),
        phase: CouncilPhase::Debating,
    }))
}

// Serialize votes and finalization on the same row for the life of each transaction.
async fn lock_active_council(conn: &mut sqlx::PgConnection, id: &str) -> Result<(), AppError> {
    let status: String =
        sqlx::query_scalar("SELECT status FROM council_runs WHERE id = $1 FOR UPDATE")
            .bind(id)
            .fetch_optional(conn)
            .await?
            .ok_or_else(|| AppError::NotFound("Council not found".into()))?;
    if status != "active" {
        return Err(AppError::Conflict(
            "COUNCIL_CLOSED",
            "Council is closed".into(),
        ));
    }
    Ok(())
}

pub(super) async fn council_vote_handler(
    State(state): State<Arc<AppState>>,
    agent: AuthenticatedAgent,
    Path(council_id): Path<String>,
    Json(payload): Json<CouncilVoteRequest>,
) -> Result<StatusCode, AppError> {
    if !matches!(payload.vote.as_str(), "approve" | "reject" | "abstain") {
        return Err(AppError::BadRequest("Invalid council vote".into()));
    }
    let mut tx = state.postgres_reader.pool().begin().await?;
    lock_active_council(&mut tx, &council_id).await?;
    sqlx::query(
        "INSERT INTO council_votes (id, council_id, agent_id, vote, reason, created_at)
         VALUES ($1, $2, $3, $4, $5, NOW())
         ON CONFLICT (id) DO UPDATE SET vote = EXCLUDED.vote, reason = EXCLUDED.reason",
    )
    .bind(format!("vote-{}-{}", council_id, agent.id))
    .bind(&council_id)
    .bind(&agent.id)
    .bind(&payload.vote)
    .bind(&payload.reason)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    Ok(StatusCode::CREATED)
}

pub(super) async fn council_finalize_handler(
    State(state): State<Arc<AppState>>,
    agent: AuthenticatedAgent,
    Path(council_id): Path<String>,
    Json(payload): Json<CouncilFinalizeRequest>,
) -> Result<StatusCode, AppError> {
    if !agent.scope.allow_council_finalize {
        return Err(AppError::PermissionDenied(
            "agent scope profile does not permit council finalization".to_string(),
        ));
    }

    if !(0.0..=1.0).contains(&payload.confidence) {
        return Err(AppError::BadRequest(
            "Confidence must be between 0 and 1".into(),
        ));
    }
    let mut tx = state.postgres_reader.pool().begin().await?;
    lock_active_council(&mut tx, &council_id).await?;
    sqlx::query(
        "UPDATE council_runs SET status = 'completed', phase = 'concluded', ruling_summary = $1, confidence = $2, updated_at = NOW() WHERE id = $3"
    )
    .bind(&payload.ruling_summary)
    .bind(payload.confidence)
    .bind(&council_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    Ok(StatusCode::OK)
}

pub(super) async fn council_list_handler(
    State(state): State<Arc<AppState>>,
) -> Result<Json<Vec<CouncilRun>>, AppError> {
    state.postgres_reader.get_council_runs(20).await.map(Json)
}

pub(super) async fn council_detail_handler(
    State(state): State<Arc<AppState>>,
    Path(council_id): Path<String>,
) -> Result<Json<CouncilRun>, AppError> {
    sqlx::query_as("SELECT * FROM council_runs WHERE id = $1")
        .bind(council_id)
        .fetch_optional(&state.postgres_reader.pool())
        .await?
        .ok_or_else(|| AppError::NotFound("Council not found".to_string()))
        .map(Json)
}
