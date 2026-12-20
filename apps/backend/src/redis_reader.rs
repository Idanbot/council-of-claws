use crate::models::*;
use redis::aio::ConnectionManager;
use redis::AsyncCommands;
use serde_json::Value;

#[derive(Clone)]
pub struct RedisReader {
    client: ConnectionManager,
    heartbeat_ttl: i64,
}

impl RedisReader {
    pub fn new(client: ConnectionManager, heartbeat_ttl: i64) -> Self {
        RedisReader {
            client,
            heartbeat_ttl,
        }
    }

    pub fn connection_manager(&self) -> ConnectionManager {
        self.client.clone()
    }

    async fn get_json_value(&self, key: &str) -> Result<Option<Value>, String> {
        let mut conn = self.client.clone();
        let data: Option<String> = conn
            .get(key)
            .await
            .map_err(|e| format!("Redis error: {}", e))?;

        let Some(data) = data else {
            return Ok(None);
        };

        let json: Value =
            serde_json::from_str(&data).map_err(|e| format!("JSON parse error: {}", e))?;

        Ok(Some(json))
    }

    pub async fn get_openclaw_status(&self) -> Result<Option<OpenClawStatus>, String> {
        let Some(json) = self.get_json_value("dash:openclaw:status").await? else {
            return Ok(None);
        };

        serde_json::from_value(json)
            .map(Some)
            .map_err(|e| format!("JSON parse error: {}", e))
    }

    pub async fn record_heartbeat(&self, agent: &Agent, status: &str) -> Result<(), AppError> {
        // Keep one field per registered identity. A read never overwrites a concurrent heartbeat.
        let payload =
            serde_json::to_string(agent).map_err(|e| AppError::Internal(e.to_string()))?;
        redis::pipe()
            .atomic()
            .hset("dash:agents:heartbeats", &agent.agent_id, payload)
            .ignore()
            .cmd("XADD")
            .arg("coc:events:heartbeat")
            .arg("MAXLEN")
            .arg("~")
            .arg(10000)
            .arg("*")
            .arg("agent_id")
            .arg(&agent.agent_id)
            .arg("status")
            .arg(status)
            .arg("task_id")
            .arg(agent.current_task_id.as_deref().unwrap_or(""))
            .ignore()
            .query_async::<()>(&mut self.client.clone())
            .await
            .map_err(|e| AppError::Redis(e.to_string()))
    }

    pub async fn all_heartbeats(&self) -> Result<Vec<Agent>, String> {
        let rows: Vec<String> = self
            .client
            .clone()
            .hvals("dash:agents:heartbeats")
            .await
            .map_err(|e| e.to_string())?;
        rows.into_iter()
            .map(|row| serde_json::from_str(&row).map_err(|e| e.to_string()))
            .collect()
    }

    pub async fn get_agents_status(&self) -> Result<Vec<Agent>, String> {
        let now = chrono::Utc::now().timestamp();
        Ok(self
            .all_heartbeats()
            .await?
            .into_iter()
            .filter(|a| now.saturating_sub(a.last_heartbeat_ts) <= self.heartbeat_ttl)
            .collect())
    }

    pub async fn get_recent_events(&self) -> Result<Vec<DashboardEvent>, String> {
        let rows: Vec<String> = self
            .client
            .clone()
            .lrange("dash:events:feed", 0, 24)
            .await
            .map_err(|e| e.to_string())?;
        rows.into_iter()
            .map(|row| serde_json::from_str(&row).map_err(|e| e.to_string()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_agent_deserialization() {
        let json_str = r#"{
            "agent_id": "director",
            "state": "working",
            "current_task_id": "task-001",
            "priority": "critical",
            "model": "claude-3.5-sonnet",
            "last_heartbeat_ts": 1713473395,
            "elapsed_seconds": 120
        }"#;

        let agent: Agent = serde_json::from_str(json_str).unwrap();
        assert_eq!(agent.agent_id, "director");
    }
}
