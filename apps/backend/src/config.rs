use axum::http::HeaderValue;
use std::{collections::HashMap, env, path::PathBuf};

pub struct Config {
    pub app_port: u16,
    pub redis_url: String,
    pub database_url: String,
    pub log_level: String,
    pub timezone: String,
    pub openclaw_state_path: PathBuf,
    pub skills_dir: PathBuf,
    pub backend_log_path: PathBuf,
    pub vault_path: PathBuf,
    pub vault_name: String,
    pub gateway_host: String,
    pub gateway_port: u16,
    pub heartbeat_ttl: i64,
    pub agent_tokens: HashMap<String, String>,
    pub operator_token: Option<String>,
    pub cors_origins: Vec<HeaderValue>,
    pub telegram_bot_token: Option<String>,
    pub telegram_chat_id: Option<String>,
}

fn optional(name: &str) -> Option<String> {
    env::var(name)
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
}

fn setting(name: &str, default: &str) -> String {
    optional(name).unwrap_or_else(|| default.to_owned())
}

impl Config {
    pub fn from_env() -> Self {
        let agent_tokens = setting("AGENT_TOKENS", "")
            .split(',')
            .filter_map(|pair| pair.split_once('='))
            .map(|(agent, token)| (agent.trim().to_owned(), token.trim().to_owned()))
            .filter(|(agent, token)| {
                !agent.is_empty() && !token.is_empty() && !token.starts_with("change-me")
            })
            .collect();
        let cors_origins = setting("CORS_ORIGINS", "")
            .split(',')
            .map(str::trim)
            .filter(|origin| !origin.is_empty())
            .map(|origin| {
                assert!(
                    origin.starts_with("http://") || origin.starts_with("https://"),
                    "CORS_ORIGINS requires explicit HTTP(S) origins"
                );
                origin.parse().expect("invalid CORS origin")
            })
            .collect();
        Self {
            app_port: setting("APP_PORT", "8080")
                .parse()
                .expect("invalid APP_PORT"),
            redis_url: setting("REDIS_URL", "redis://redis:6379"),
            database_url: setting(
                "DATABASE_URL",
                "postgresql://council:council-dev-password@postgres:5432/council",
            ),
            log_level: setting("RUST_LOG", &setting("LOG_LEVEL", "info")),
            timezone: setting("TIMEZONE", &setting("TZ", "UTC")),
            openclaw_state_path: setting("OPENCLAW_STATE_PATH", "./data/openclaw").into(),
            skills_dir: setting("SKILLS_DIR", "./.agents/skills").into(),
            backend_log_path: setting("BACKEND_LOG_PATH", "logs/backend.log").into(),
            vault_path: setting("OBSIDIAN_VAULT_PATH", "./data/obsidian").into(),
            vault_name: setting("OBSIDIAN_VAULT_NAME", "obsidian"),
            gateway_host: setting("GATEWAY_HOST", "gateway"),
            gateway_port: setting("GATEWAY_PORT", "18789")
                .parse()
                .expect("invalid GATEWAY_PORT"),
            heartbeat_ttl: setting("AGENT_HEARTBEAT_TTL_SECS", "120")
                .parse()
                .ok()
                .filter(|v| *v > 0)
                .unwrap_or(120),
            agent_tokens,
            operator_token: optional("OPERATOR_TOKEN").filter(|v| !v.starts_with("change-me")),
            cors_origins,
            telegram_bot_token: optional("TELEGRAM_BOT_TOKEN"),
            telegram_chat_id: optional("TELEGRAM_CHAT_ID").or_else(|| {
                setting("TELEGRAM_ALLOWED_USER_IDS", "")
                    .split(',')
                    .map(str::trim)
                    .find(|v| !v.is_empty())
                    .map(str::to_owned)
            }),
        }
    }
}
