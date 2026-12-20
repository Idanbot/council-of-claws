ALTER TABLE model_usage ADD COLUMN IF NOT EXISTS latency_ms BIGINT;
CREATE INDEX IF NOT EXISTS idx_model_usage_created_at ON model_usage (created_at);
CREATE INDEX IF NOT EXISTS idx_model_usage_agent ON model_usage (agent_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_runs_agent ON agent_runs (agent_id, started_at DESC);
CREATE INDEX IF NOT EXISTS idx_runs_task ON agent_runs (task_id, started_at DESC);
