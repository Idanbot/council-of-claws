use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::fmt;

// ============ Error Handling ============

#[derive(Debug)]
pub enum AppError {
    Database(String),
    Redis(String),
    Auth(String),
    NotFound(String),
    BadRequest(String),
    Conflict(&'static str, String),
    Internal(String),
    PermissionDenied(String),
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let (status, code, message) = match self {
            AppError::Database(m) => (StatusCode::INTERNAL_SERVER_ERROR, "DATABASE_ERROR", m),
            AppError::Redis(m) => (StatusCode::INTERNAL_SERVER_ERROR, "REDIS_ERROR", m),
            AppError::Auth(m) => (StatusCode::UNAUTHORIZED, "AUTH_FAILED", m),
            AppError::NotFound(m) => (StatusCode::NOT_FOUND, "NOT_FOUND", m),
            AppError::Conflict(code, m) => (StatusCode::CONFLICT, code, m),
            AppError::BadRequest(m) => (StatusCode::BAD_REQUEST, "BAD_REQUEST", m),
            AppError::Internal(m) => (StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL_ERROR", m),
            AppError::PermissionDenied(m) => (StatusCode::FORBIDDEN, "PERMISSION_DENIED", m),
        };

        let message = if status.is_server_error() {
            tracing::error!(code, %message, "request failed");
            "service operation failed".to_owned()
        } else {
            message
        };
        let body = Json(json!({
            "code": code,
            "message": message,
        }));

        (status, body).into_response()
    }
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AppError::Database(m) => write!(f, "Database error: {}", m),
            AppError::Redis(m) => write!(f, "Redis error: {}", m),
            AppError::Auth(m) => write!(f, "Auth error: {}", m),
            AppError::NotFound(m) => write!(f, "Not found: {}", m),
            AppError::Conflict(code, m) => write!(f, "{code}: {m}"),
            AppError::BadRequest(m) => write!(f, "Bad request: {}", m),
            AppError::Internal(m) => write!(f, "Internal error: {}", m),
            AppError::PermissionDenied(m) => write!(f, "Permission denied: {}", m),
        }
    }
}

impl std::error::Error for AppError {}

impl From<sqlx::Error> for AppError {
    fn from(e: sqlx::Error) -> Self {
        Self::Database(e.to_string())
    }
}
impl From<tokio::task::JoinError> for AppError {
    fn from(e: tokio::task::JoinError) -> Self {
        Self::Internal(e.to_string())
    }
}
impl From<std::io::Error> for AppError {
    fn from(e: std::io::Error) -> Self {
        Self::Internal(e.to_string())
    }
}

// ============ Health & Status ============

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealthResponse {
    pub service: String,
    pub status: String,
    pub timestamp: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServiceHealth {
    pub name: String,
    pub status: HealthStatus,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum HealthStatus {
    Healthy,
    Degraded,
    Unhealthy,
}

// ============ Agent Related ============

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Agent {
    pub agent_id: String,
    pub state: AgentState,
    pub current_task_id: Option<String>,
    pub priority: TaskPriority,
    pub model: String,
    pub last_heartbeat_ts: i64,
    pub elapsed_seconds: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfiguredAgent {
    pub agent_id: String,
    pub role: String,
    pub primary_model: String,
    pub fallbacks: Vec<String>,
    pub priority: TaskPriority,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentStatusSnapshot {
    pub configured: ConfiguredAgent,
    pub live: Option<Agent>,
    pub heartbeat_age_seconds: Option<i64>,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentsStatusReport {
    pub generated_at: DateTime<Utc>,
    pub heartbeat_ttl_seconds: i64,
    pub configured_count: usize,
    pub live_count: usize,
    pub stale_count: usize,
    pub agents: Vec<AgentStatusSnapshot>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum AgentState {
    Idle,
    Working,
    Reviewing,
    Blocked,
    Completed,
    Failed,
}

// ============ Task Related ============

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct Task {
    pub id: String,
    pub description: Option<String>,
    pub created_by_agent: Option<String>,
    pub title: String,
    pub priority: TaskPriority,
    pub status: TaskStatus,
    pub owner_agent: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub blocked_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum TaskPriority {
    Critical,
    High,
    Normal,
    Low,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum TaskStatus {
    Pending,
    InProgress,
    Reviewing,
    Blocked,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum MissionStatus {
    Active,
    Closed,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct Mission {
    pub id: String,
    pub root_task_id: String,
    pub title: String,
    pub description: String,
    pub status: MissionStatus,
    pub created_by_agent: String,
    pub closed_by_agent: Option<String>,
    pub created_at: DateTime<Utc>,
    pub closed_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskCreateRequest {
    pub title: String,
    pub description: String,
    pub priority: TaskPriority,
    pub target_agent_id: String,
    pub mission_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskCreateResponse {
    pub task_id: String,
    pub status: String,
    pub assigned_to: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskCompleteRequest {
    pub notes: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskFailRequest {
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MissionCreateRequest {
    pub title: String,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MissionCreateResponse {
    pub mission_id: String,
    pub root_task_id: String,
    pub status: MissionStatus,
    pub created_at: DateTime<Utc>,
    pub created_by_agent: String,
    pub title: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MissionCloseRequest {
    pub notes: Option<String>,
    pub obsidian_vault_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MissionCloseSummary {
    pub all_valid_end_state: bool,
    pub failed_tasks: Vec<String>,
    pub warning_tasks: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MissionCloseResponse {
    pub mission_id: String,
    pub status: MissionStatus,
    pub closed_at: DateTime<Utc>,
    pub closed_by_agent: String,
    pub subtask_count: i64,
    pub subtask_complete_count: i64,
    pub obsidian_doc_url: String,
    pub summary: MissionCloseSummary,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum CouncilPhase {
    Debating,
    Voting,
    Concluded,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HeartbeatRequest {
    pub status: String,
    pub current_task_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReportUsageRequest {
    pub model_name: String,
    pub prompt_tokens: i32,
    pub completion_tokens: i32,
    pub latency_ms: i64,
    pub estimated_cost_usd: Option<f64>,
}

// ============ Agent Runs ============

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct AgentRun {
    pub id: String,
    pub agent_id: String,
    pub task_id: String,
    pub model_name: String,
    pub status: String,
    pub started_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
}

// ============ Model Usage ============

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct ModelUsage {
    pub id: String,
    pub agent_id: String,
    pub model_name: String,
    pub prompt_tokens: i32,
    pub completion_tokens: i32,
    pub total_tokens: i32,
    pub estimated_cost_usd: f64,
    pub latency_ms: Option<i64>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnalyticsSummary {
    pub providers: Vec<ProviderAnalytics>,
    pub hourly_usage: Vec<UsageDataPoint>,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct ProviderAnalytics {
    pub provider: String,
    pub avg_latency_ms: f64,
    pub total_cost_usd: f64,
    pub total_tokens: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct UsageDataPoint {
    pub timestamp: DateTime<Utc>,
    pub tokens: i64,
    pub cost_usd: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillDefinition {
    pub id: String,
    pub name: String,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminConfigUpdate {
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminConfigResponse {
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TelegramRequest {
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsageSummary {
    pub total_tokens: i64,
    pub total_cost_usd: f64,
    pub by_agent: Vec<UsageByAgent>,
    pub by_model: Vec<UsageByModel>,
    pub by_day: Vec<UsageByDay>,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct UsageByAgent {
    pub agent_id: String,
    pub tokens: i64,
    pub cost_usd: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct UsageByModel {
    pub model_name: String,
    pub tokens: i64,
    pub cost_usd: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct UsageByDay {
    pub day: String,
    pub tokens: i64,
    pub cost_usd: f64,
}

// ============ Council Related ============

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct CouncilRun {
    pub id: String,
    pub title: String,
    pub status: String,
    pub phase: CouncilPhase,
    pub director_agent: String,
    pub participants: Vec<String>,
    pub ruling_summary: Option<String>,
    pub confidence: Option<f64>,
    pub obsidian_path: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum LogLevel {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogEvent {
    pub agent_id: String,
    pub level: LogLevel,
    pub message: String,
    pub target: Option<String>,
    pub timestamp: DateTime<Utc>,
    pub metadata: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogRequest {
    pub level: LogLevel,
    pub message: String,
    pub target: Option<String>,
    pub metadata: Option<serde_json::Value>,
}

// ============ Events ============

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DashboardEvent {
    pub level: EventLevel,
    pub summary: String,
    pub stream_connection: String,
    pub timestamp: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EventLevel {
    Info,
    Warn,
    Error,
}

// ============ System Health ============

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemHealth {
    pub timestamp: i64,
    pub redis: ServiceMetrics,
    pub postgres: ServiceMetrics,
    pub backend: ServiceMetrics,
    pub frontend: ServiceMetrics,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServiceMetrics {
    pub status: String,
    pub message: Option<String>,
}

// ============ Queue Summary ============

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueueSummary {
    pub pending_critical: i32,
    pub pending_high: i32,
    pub pending_normal: i32,
    pub pending_low: i32,
    pub in_progress: i32,
    pub reviewing: i32,
    pub blocked: i32,
    pub completed: i32,
    pub failed: i32,
}

// ============ Overview ============

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Overview {
    pub total_cost_usd: f64,
    pub system_health: SystemHealth,
    pub active_agents: Vec<Agent>,
    pub configured_agents: Vec<ConfiguredAgent>,
    pub queue_summary: QueueSummary,
    pub recent_events: Vec<DashboardEvent>,
    pub council_summaries: Vec<CouncilRun>,
    pub failed_tasks: Vec<Task>,
    pub blocked_tasks: Vec<Task>,
}

// ============ Agent Identity ============

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScopeProfile {
    #[serde(default)]
    pub allow_task_create: bool,
    #[serde(default)]
    pub allow_task_claim: bool,
    #[serde(default)]
    pub allow_mission_close: bool,
    #[serde(default)]
    pub allow_council_propose: bool,
    #[serde(default)]
    pub allow_council_finalize: bool,
}

// ============ Council State Machine ============

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CouncilProposeRequest {
    pub title: String,
    pub initial_summary: String,
    pub participants: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CouncilProposeResponse {
    pub council_id: String,
    pub status: String,
    pub phase: CouncilPhase,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CouncilVoteRequest {
    pub vote: String, // approve, reject, abstain
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CouncilFinalizeRequest {
    pub ruling_summary: String,
    pub confidence: f64,
}

// ============ Secret Rotation ============

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SecretRotateRequest {
    pub new_secret: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SecretRotateResponse {
    pub rotated_at: DateTime<Utc>,
}

// ============ Audit Related ============

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct AuditEvent {
    pub id: String,
    pub request_id: Option<String>,
    pub agent_id: Option<String>,
    pub operation: String,
    pub resource_type: Option<String>,
    pub resource_id: Option<String>,
    pub allowed: bool,
    pub result: Option<String>,
    pub reason: Option<String>,
    pub metadata: Option<serde_json::Value>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagnosticsCheck {
    pub name: String,
    pub status: String,
    pub info: String,
    pub duration_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagnosticsReport {
    pub generated_at: DateTime<Utc>,
    pub overall_status: String,
    pub checks: Vec<DiagnosticsCheck>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderStatus {
    pub provider: String,
    pub enabled: bool,
    pub configured: bool,
    pub discovered: bool,
    pub status: String,
    pub via: Option<String>,
    pub base_url: Option<String>,
    pub model_count: usize,
    pub available_models: Vec<String>,
    pub configured_model_refs: Vec<String>,
    pub auth_profiles: Vec<String>,
    pub issues: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelProviderStatus {
    pub generated_at: DateTime<Utc>,
    pub snapshot: OpenClawSnapshotMeta,
    pub providers: Vec<ProviderStatus>,
    pub configured_agents: Vec<ConfiguredAgent>,
    pub available_model_refs: Vec<String>,
    pub invalid_model_refs: Vec<String>,
    pub issues: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenClawStatus {
    pub schema_version: i32,
    pub snapshot_fingerprint: String,
    pub status: String,
    pub generated_at: DateTime<Utc>,
    pub last_success_at: DateTime<Utc>,
    pub source_path: String,
    pub config_path: String,
    pub source_mtime: Option<DateTime<Utc>>,
    pub runtime_state_available: bool,
    pub configured_agents: Vec<ConfiguredAgent>,
    pub providers: Vec<ProviderStatus>,
    pub available_model_refs: Vec<String>,
    pub configured_model_refs: Vec<String>,
    pub invalid_model_refs: Vec<String>,
    pub issues: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminRuntimeStatus {
    pub generated_at: DateTime<Utc>,
    pub snapshot: OpenClawSnapshotMeta,
    pub history: OpenClawSnapshotHistorySummary,
    pub gateway: ServiceMetrics,
    pub providers: Vec<ProviderStatus>,
    pub backend_log_tail: Vec<String>,
    pub notes: Vec<String>,
    pub openclaw_source_path: String,
    pub runtime_state_available: bool,
    pub issues: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenClawSnapshotMeta {
    pub schema_version: i32,
    pub snapshot_fingerprint: String,
    pub status: String,
    pub generated_at: DateTime<Utc>,
    pub last_success_at: DateTime<Utc>,
    pub source_mtime: Option<DateTime<Utc>>,
    pub snapshot_age_seconds: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenClawSnapshotHistorySummary {
    pub snapshot_count: i64,
    pub latest_generated_at: Option<DateTime<Utc>>,
    pub latest_persisted_at: Option<DateTime<Utc>>,
    pub latest_snapshot_fingerprint: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum AuditOperation {
    TaskCreate,
    TaskClaim,
    TaskStatusSet,
    TaskComplete,
    TaskFail,
    MissionCreate,
    MissionClose,
    CouncilPropose,
    CouncilCreate,
    CouncilRoundRecord,
    CouncilFinalize,
    AgentHeartbeat,
    AgentStatusSet,
}

impl fmt::Display for AuditOperation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let value = serde_json::to_value(self).map_err(|_| fmt::Error)?;
        f.write_str(value.as_str().unwrap_or_default())
    }
}
