use crate::models::*;
use sqlx::{types::Json, PgConnection, PgPool};

#[derive(Clone)]
pub struct PostgresReader {
    pool: PgPool,
}

impl PostgresReader {
    pub fn new(pool: PgPool) -> Self {
        PostgresReader { pool }
    }

    pub fn pool(&self) -> PgPool {
        self.pool.clone()
    }

    pub async fn get_tasks(&self, limit: usize, offset: usize) -> Result<Vec<Task>, AppError> {
        sqlx::query_as::<_, Task>("SELECT * FROM tasks ORDER BY created_at DESC LIMIT $1 OFFSET $2")
            .bind(limit as i64)
            .bind(offset as i64)
            .fetch_all(&self.pool)
            .await
            .map_err(|e| AppError::Database(e.to_string()))
    }

    pub async fn get_task(&self, id: &str) -> Result<Option<Task>, AppError> {
        sqlx::query_as::<_, Task>("SELECT * FROM tasks WHERE id = $1")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| AppError::Database(e.to_string()))
    }

    pub async fn create_task(
        &self,
        request: &TaskCreateRequest,
        actor: &str,
    ) -> Result<Task, AppError> {
        let mut tx = self.pool.begin().await?;
        // Serialize subtask creation with close, including the zero-subtask case.
        if let Some(id) = &request.mission_id {
            Self::lock_active_mission(&mut tx, id).await?;
        }
        let task = Self::insert_task(&mut tx, request, actor, TaskStatus::Pending).await?;
        tx.commit().await?;
        Ok(task)
    }

    async fn insert_task(
        conn: &mut PgConnection,
        request: &TaskCreateRequest,
        actor: &str,
        status: TaskStatus,
    ) -> Result<Task, AppError> {
        let task: Task = sqlx::query_as(
            "INSERT INTO tasks (id, title, description, priority, status, owner_agent, mission_id,
                created_by_agent, started_at, created_at, updated_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, CASE WHEN $5 = 'in_progress' THEN NOW() END, NOW(), NOW())
             RETURNING *"
        ).bind(format!("task-{}", uuid::Uuid::new_v4()))
        .bind(&request.title).bind(&request.description).bind(&request.priority).bind(status)
        .bind(&request.target_agent_id).bind(&request.mission_id).bind(actor)
        .fetch_one(&mut *conn).await?;
        Self::task_event(
            conn,
            &task.id,
            "created",
            &format!("Task created: {}", task.title),
        )
        .await?;
        Ok(task)
    }

    async fn task_event(
        conn: &mut PgConnection,
        id: &str,
        event: &str,
        summary: &str,
    ) -> Result<(), AppError> {
        sqlx::query("INSERT INTO task_events (id, task_id, event_type, summary, created_at) VALUES ($1,$2,$3,$4,NOW())")
            .bind(format!("evt-{}", uuid::Uuid::new_v4())).bind(id).bind(event).bind(summary)
            .execute(conn).await?;
        Ok(())
    }

    pub async fn create_mission(
        &self,
        title: &str,
        description: &str,
        actor: &str,
    ) -> Result<Mission, AppError> {
        let mut tx = self.pool.begin().await?;
        let mission_id = format!("mission-{}", uuid::Uuid::new_v4());
        let root = Self::insert_task(
            &mut tx,
            &TaskCreateRequest {
                title: format!("Mission Root: {title}"),
                description: description.to_owned(),
                priority: TaskPriority::High,
                target_agent_id: actor.to_owned(),
                mission_id: Some(mission_id.clone()),
            },
            actor,
            TaskStatus::InProgress,
        )
        .await?;
        let mission = sqlx::query_as(
            "INSERT INTO missions (id, root_task_id, title, description, status, created_by_agent, created_at)
             VALUES ($1,$2,$3,$4,'active',$5,NOW()) RETURNING *"
        ).bind(mission_id).bind(root.id).bind(title).bind(description).bind(actor)
            .fetch_one(&mut *tx).await?;
        tx.commit().await?;
        Ok(mission)
    }

    pub async fn lock_active_mission(
        conn: &mut PgConnection,
        id: &str,
    ) -> Result<Mission, AppError> {
        let mission: Mission = sqlx::query_as("SELECT * FROM missions WHERE id = $1 FOR UPDATE")
            .bind(id)
            .fetch_optional(conn)
            .await?
            .ok_or_else(|| AppError::NotFound("mission not found".into()))?;
        if mission.status != MissionStatus::Active {
            return Err(AppError::Conflict(
                "MISSION_CLOSED",
                "mission already closed".into(),
            ));
        }
        Ok(mission)
    }

    pub async fn get_all_missions(&self) -> Result<Vec<Mission>, AppError> {
        sqlx::query_as::<_, Mission>("SELECT * FROM missions ORDER BY created_at DESC")
            .fetch_all(&self.pool)
            .await
            .map_err(|e| AppError::Database(e.to_string()))
    }

    pub async fn get_mission_subtasks(
        conn: &mut PgConnection,
        mission: &Mission,
    ) -> Result<Vec<Task>, AppError> {
        Ok(sqlx::query_as(
            "SELECT * FROM tasks WHERE mission_id = $1 AND id != $2 ORDER BY created_at FOR UPDATE",
        )
        .bind(&mission.id)
        .bind(&mission.root_task_id)
        .fetch_all(conn)
        .await?)
    }

    pub async fn close_mission(
        conn: &mut PgConnection,
        mission: &Mission,
        actor: &str,
    ) -> Result<Mission, AppError> {
        let closed = sqlx::query_as(
            "UPDATE missions SET status = 'closed', closed_by_agent = $1, closed_at = NOW()
                WHERE id = $2 AND status = 'active' RETURNING *",
        )
        .bind(actor)
        .bind(&mission.id)
        .fetch_one(&mut *conn)
        .await?;
        sqlx::query("UPDATE tasks SET status = 'completed', updated_at = NOW(), completed_at = NOW() WHERE id = $1")
            .bind(&mission.root_task_id).execute(&mut *conn).await?;
        Self::task_event(conn, &mission.root_task_id, "completed", "Mission closed").await?;
        Ok(closed)
    }

    pub async fn get_agent_runs(&self, agent_id: &str) -> Result<Vec<AgentRun>, AppError> {
        Ok(sqlx::query_as(
            "SELECT * FROM agent_runs WHERE agent_id = $1 ORDER BY started_at DESC LIMIT 10",
        )
        .bind(agent_id)
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn get_task_runs(&self, task_id: &str) -> Result<Vec<AgentRun>, AppError> {
        Ok(sqlx::query_as(
            "SELECT * FROM agent_runs WHERE task_id = $1 ORDER BY started_at DESC LIMIT 10",
        )
        .bind(task_id)
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn get_model_usage(&self, agent_id: &str) -> Result<Vec<ModelUsage>, AppError> {
        Ok(sqlx::query_as("SELECT id, agent_id, model_name, prompt_tokens, completion_tokens, total_tokens,
            estimated_cost_usd, latency_ms, created_at FROM model_usage WHERE agent_id = $1 ORDER BY created_at DESC LIMIT 10")
            .bind(agent_id).fetch_all(&self.pool).await?)
    }

    pub async fn usage_by_agent(&self) -> Result<Vec<UsageByAgent>, AppError> {
        Ok(sqlx::query_as(
            "SELECT agent_id, SUM(total_tokens) AS tokens, SUM(estimated_cost_usd) AS cost_usd
            FROM model_usage GROUP BY agent_id ORDER BY tokens DESC, agent_id",
        )
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn usage_by_model(&self) -> Result<Vec<UsageByModel>, AppError> {
        Ok(sqlx::query_as(
            "SELECT model_name, SUM(total_tokens) AS tokens, SUM(estimated_cost_usd) AS cost_usd
            FROM model_usage GROUP BY model_name ORDER BY tokens DESC, model_name",
        )
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn analytics(&self) -> Result<AnalyticsSummary, AppError> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *tx)
            .await?;
        let providers = sqlx::query_as(
            "SELECT split_part(model_name, '/', 1) AS provider,
                    COALESCE(AVG(latency_ms), 0)::float8 AS avg_latency_ms,
                    SUM(estimated_cost_usd) AS total_cost_usd, SUM(total_tokens) AS total_tokens
             FROM model_usage WHERE created_at BETWEEN NOW() - INTERVAL '24 hours' AND NOW()
             GROUP BY provider ORDER BY provider",
        )
        .fetch_all(&mut *tx)
        .await?;
        let hourly_usage = sqlx::query_as(
            "SELECT date_trunc('hour', created_at, 'UTC') AS timestamp,
                    SUM(total_tokens) AS tokens, SUM(estimated_cost_usd) AS cost_usd
             FROM model_usage WHERE created_at BETWEEN NOW() - INTERVAL '24 hours' AND NOW()
             GROUP BY 1 ORDER BY 1",
        )
        .fetch_all(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(AnalyticsSummary {
            providers,
            hourly_usage,
        })
    }

    pub async fn get_council_runs(&self, limit: usize) -> Result<Vec<CouncilRun>, AppError> {
        sqlx::query_as::<_, CouncilRun>(
            "SELECT * FROM council_runs ORDER BY created_at DESC LIMIT $1",
        )
        .bind(limit as i64)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| AppError::Database(e.to_string()))
    }

    pub async fn get_failed_tasks(&self) -> Result<Vec<Task>, AppError> {
        sqlx::query_as::<_, Task>(
            "SELECT * FROM tasks WHERE status = 'failed' ORDER BY updated_at DESC LIMIT 10",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|e| AppError::Database(e.to_string()))
    }

    pub async fn get_blocked_tasks(&self) -> Result<Vec<Task>, AppError> {
        sqlx::query_as::<_, Task>(
            "SELECT * FROM tasks WHERE status = 'blocked' ORDER BY updated_at DESC LIMIT 10",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|e| AppError::Database(e.to_string()))
    }

    pub async fn get_audit_events(&self, limit: usize) -> Result<Vec<AuditEvent>, AppError> {
        sqlx::query_as::<_, AuditEvent>(
            "SELECT id, request_id, agent_id, operation, resource_type, resource_id, allowed, result, reason, metadata, created_at
             FROM audit_events ORDER BY created_at DESC LIMIT $1",
        )
        .bind(limit as i64)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| AppError::Database(e.to_string()))
    }

    pub async fn persist_openclaw_snapshot(
        &self,
        snapshot: &OpenClawStatus,
    ) -> Result<bool, AppError> {
        let payload = serde_json::to_value(snapshot)
            .map_err(|e| AppError::Internal(format!("Serialize OpenClaw snapshot error: {e}")))?;

        let result = sqlx::query(
            "INSERT INTO openclaw_snapshots (
                id,
                schema_version,
                snapshot_fingerprint,
                status,
                source_path,
                config_path,
                source_mtime,
                generated_at,
                last_success_at,
                provider_count,
                configured_agent_count,
                available_model_ref_count,
                invalid_model_ref_count,
                payload
            ) VALUES (
                $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14
            )
            ON CONFLICT (snapshot_fingerprint) DO NOTHING",
        )
        .bind(format!("openclaw-{}", snapshot.snapshot_fingerprint))
        .bind(snapshot.schema_version)
        .bind(&snapshot.snapshot_fingerprint)
        .bind(&snapshot.status)
        .bind(&snapshot.source_path)
        .bind(&snapshot.config_path)
        .bind(snapshot.source_mtime)
        .bind(snapshot.generated_at)
        .bind(snapshot.last_success_at)
        .bind(snapshot.providers.len() as i32)
        .bind(snapshot.configured_agents.len() as i32)
        .bind(snapshot.available_model_refs.len() as i32)
        .bind(snapshot.invalid_model_refs.len() as i32)
        .bind(Json(payload))
        .execute(&self.pool)
        .await
        .map_err(|e| AppError::Database(e.to_string()))?;

        Ok(result.rows_affected() > 0)
    }

    pub async fn get_queue_summary(&self) -> Result<QueueSummary, AppError> {
        let row = sqlx::query(
            "SELECT
                COUNT(*) FILTER (WHERE status = 'pending' AND priority = 'critical')::INT as pending_critical,
                COUNT(*) FILTER (WHERE status = 'pending' AND priority = 'high')::INT as pending_high,
                COUNT(*) FILTER (WHERE status = 'pending' AND priority = 'normal')::INT as pending_normal,
                COUNT(*) FILTER (WHERE status = 'pending' AND priority = 'low')::INT as pending_low,
                COUNT(*) FILTER (WHERE status = 'in_progress')::INT as in_progress,
                COUNT(*) FILTER (WHERE status = 'reviewing')::INT as reviewing,
                COUNT(*) FILTER (WHERE status = 'blocked')::INT as blocked,
                COUNT(*) FILTER (WHERE status = 'completed')::INT as completed,
                COUNT(*) FILTER (WHERE status = 'failed')::INT as failed
             FROM tasks"
        )
        .fetch_one(&self.pool)
        .await
        .map_err(|e| AppError::Database(e.to_string()))?;

        use sqlx::Row;
        Ok(QueueSummary {
            pending_critical: row.get("pending_critical"),
            pending_high: row.get("pending_high"),
            pending_normal: row.get("pending_normal"),
            pending_low: row.get("pending_low"),
            in_progress: row.get("in_progress"),
            reviewing: row.get("reviewing"),
            blocked: row.get("blocked"),
            completed: row.get("completed"),
            failed: row.get("failed"),
        })
    }

    pub async fn transition_task(
        &self,
        id: &str,
        actor: &str,
        next: TaskStatus,
        notes: Option<&str>,
    ) -> Result<(), AppError> {
        let (previous, event) = match next {
            TaskStatus::InProgress => ("pending", "claimed"),
            TaskStatus::Completed => ("in_progress", "completed"),
            TaskStatus::Failed => ("in_progress", "failed"),
            _ => return Err(AppError::BadRequest("unsupported task transition".into())),
        };
        let mut tx = self.pool.begin().await?;
        let updated = sqlx::query(
            "UPDATE tasks SET status = $1, updated_at = NOW(),
                started_at = CASE WHEN $1 = 'in_progress' THEN NOW() ELSE started_at END,
                completed_at = CASE WHEN $1 IN ('completed','failed') THEN NOW() END,
                blocked_reason = CASE WHEN $1 = 'failed' THEN $2 END
             WHERE id = $3 AND owner_agent = $4 AND status = $5
             AND NOT EXISTS (SELECT 1 FROM missions WHERE root_task_id = $3)",
        )
        .bind(next)
        .bind(notes)
        .bind(id)
        .bind(actor)
        .bind(previous)
        .execute(&mut *tx)
        .await?;
        if updated.rows_affected() != 1 {
            let owner: String = sqlx::query_scalar("SELECT owner_agent FROM tasks WHERE id = $1")
                .bind(id)
                .fetch_optional(&mut *tx)
                .await?
                .ok_or_else(|| AppError::NotFound("task not found".into()))?;
            if owner != actor {
                return Err(AppError::PermissionDenied(
                    "task belongs to another agent".into(),
                ));
            }
            return Err(AppError::Conflict(
                "TASK_STATE_CONFLICT",
                format!("task cannot be {event} in its current state"),
            ));
        }
        Self::task_event(&mut tx, id, event, notes.unwrap_or(event)).await?;
        tx.commit().await?;
        metrics::counter!("task_transitions_total", "event" => event).increment(1);
        Ok(())
    }

    pub async fn get_openclaw_snapshot_history_summary(
        &self,
    ) -> Result<OpenClawSnapshotHistorySummary, AppError> {
        let row = sqlx::query(
            "SELECT
                COUNT(*)::BIGINT AS snapshot_count,
                MAX(generated_at) AS latest_generated_at,
                MAX(created_at) AS latest_persisted_at
             FROM openclaw_snapshots",
        )
        .fetch_one(&self.pool)
        .await
        .map_err(|e| {
            AppError::Database(format!(
                "Query OpenClaw snapshot history summary error: {e}"
            ))
        })?;

        let latest_fingerprint = sqlx::query(
            "SELECT snapshot_fingerprint
             FROM openclaw_snapshots
             ORDER BY generated_at DESC, created_at DESC
             LIMIT 1",
        )
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| {
            AppError::Database(format!(
                "Query latest OpenClaw snapshot fingerprint error: {e}"
            ))
        })?
        .map(|row| {
            use sqlx::Row;
            row.try_get("snapshot_fingerprint")
        })
        .transpose()
        .map_err(|e| AppError::Database(format!("Row error: {e}")))?;

        use sqlx::Row;
        Ok(OpenClawSnapshotHistorySummary {
            snapshot_count: row
                .try_get::<i64, _>("snapshot_count")
                .map_err(|e| AppError::Database(format!("Row error: {e}")))?,
            latest_generated_at: row
                .try_get("latest_generated_at")
                .map_err(|e| AppError::Database(format!("Row error: {e}")))?,
            latest_persisted_at: row
                .try_get("latest_persisted_at")
                .map_err(|e| AppError::Database(format!("Row error: {e}")))?,
            latest_snapshot_fingerprint: latest_fingerprint,
        })
    }
}
