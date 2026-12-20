use crate::health;
use crate::models::*;
use crate::postgres_reader::PostgresReader;
use crate::redis_reader::RedisReader;

#[derive(Clone)]
pub struct SummaryBuilder {
    redis_reader: RedisReader,
    postgres_reader: PostgresReader,
}

impl SummaryBuilder {
    pub fn new(redis_reader: RedisReader, postgres_reader: PostgresReader) -> Self {
        SummaryBuilder {
            redis_reader,
            postgres_reader,
        }
    }

    pub async fn build_overview(&self) -> Result<Overview, AppError> {
        // Fetch from Redis
        let agents = self
            .redis_reader
            .get_agents_status()
            .await
            .map_err(AppError::Redis)?;
        let configured_agents = self
            .redis_reader
            .get_openclaw_status()
            .await
            .map_err(AppError::Redis)?
            .map(|status| status.configured_agents)
            .unwrap_or_default();
        let queue_summary = self.postgres_reader.get_queue_summary().await?;
        let recent_events = self
            .redis_reader
            .get_recent_events()
            .await
            .map_err(AppError::Redis)?;
        let redis_health = health::check_redis(&self.redis_reader.connection_manager()).await;
        let postgres_health = health::check_postgres(&self.postgres_reader.pool()).await;
        let system_health = SystemHealth {
            timestamp: chrono::Utc::now().timestamp(),
            redis: crate::models::ServiceMetrics {
                status: health::health_status_label(&redis_health.status).to_string(),
                message: redis_health.message,
            },
            postgres: crate::models::ServiceMetrics {
                status: health::health_status_label(&postgres_health.status).to_string(),
                message: postgres_health.message,
            },
            backend: crate::models::ServiceMetrics {
                status: "ok".to_string(),
                message: Some("Backend router active".to_string()),
            },
            frontend: crate::models::ServiceMetrics {
                status: "unknown".to_string(),
                message: Some(
                    "Frontend is checked from the dashboard container, not the backend".to_string(),
                ),
            },
        };

        // Fetch from PostgreSQL
        let active_agents = agents
            .into_iter()
            .filter(|a| a.state != AgentState::Idle)
            .collect();

        let council_summaries = self.postgres_reader.get_council_runs(5).await?;
        let failed_tasks = self.postgres_reader.get_failed_tasks().await?;
        let blocked_tasks = self.postgres_reader.get_blocked_tasks().await?;

        let total_cost_usd =
            sqlx::query_scalar("SELECT COALESCE(SUM(estimated_cost_usd),0) FROM model_usage")
                .fetch_one(&self.postgres_reader.pool())
                .await?;
        Ok(Overview {
            total_cost_usd,
            system_health,
            active_agents,
            configured_agents,
            queue_summary,
            recent_events,
            council_summaries,
            failed_tasks,
            blocked_tasks,
        })
    }

    pub async fn build_usage_summary(&self) -> Result<UsageSummary, AppError> {
        let by_day: Vec<UsageByDay> = sqlx::query_as(
            "SELECT to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD') AS day,
             SUM(total_tokens) AS tokens, SUM(estimated_cost_usd) AS cost_usd
             FROM model_usage GROUP BY day ORDER BY day",
        )
        .fetch_all(&self.postgres_reader.pool())
        .await?;
        Ok(UsageSummary {
            total_tokens: by_day.iter().map(|row| row.tokens).sum(),
            total_cost_usd: by_day.iter().map(|row| row.cost_usd).sum(),
            by_agent: self.postgres_reader.usage_by_agent().await?,
            by_model: self.postgres_reader.usage_by_model().await?,
            by_day,
        })
    }
}
