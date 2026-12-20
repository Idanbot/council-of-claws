use super::AppState;
use crate::models::{AppError, ScopeProfile, SecretRotateRequest, SecretRotateResponse};
use argon2::{
    password_hash::{PasswordHash, PasswordVerifier, SaltString},
    Argon2, PasswordHasher,
};
use axum::{
    extract::{FromRequestParts, State},
    http::{header::AUTHORIZATION, request::Parts},
    Json,
};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use subtle::ConstantTimeEq;

fn bearer(parts: &Parts) -> Result<&str, AppError> {
    parts
        .headers
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| AppError::Auth("bearer token required".into()))
}

fn check_token(provided: &str, expected: Option<&String>) -> Result<(), AppError> {
    if expected.is_some_and(|v| bool::from(Sha256::digest(v).ct_eq(&Sha256::digest(provided)))) {
        Ok(())
    } else {
        Err(AppError::Auth("invalid credentials".into()))
    }
}

pub(super) struct Operator;

impl FromRequestParts<Arc<AppState>> for Operator {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &Arc<AppState>,
    ) -> Result<Self, AppError> {
        check_token(bearer(parts)?, state.config.operator_token.as_ref())?;
        Ok(Self)
    }
}

pub(super) struct AuthenticatedAgent {
    pub id: String,
    pub scope: ScopeProfile,
}

impl FromRequestParts<Arc<AppState>> for AuthenticatedAgent {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &Arc<AppState>,
    ) -> Result<Self, AppError> {
        let token = bearer(parts)?;
        let id = parts
            .headers
            .get("x-agent-id")
            .and_then(|h| h.to_str().ok())
            .ok_or_else(|| AppError::Auth("x-agent-id required".into()))?;
        let (hash, scope) = sqlx::query_as::<_, (Option<String>, sqlx::types::Json<ScopeProfile>)>(
            "SELECT secret_hash, COALESCE(scope_profile, '{}'::jsonb) FROM agents WHERE id = $1 AND enabled",
        ).bind(id).fetch_optional(&state.postgres_reader.pool()).await?
        .ok_or_else(|| AppError::Auth("invalid credentials".into()))?;

        if let Some(hash) = hash {
            let token = token.to_owned();
            tokio::task::spawn_blocking(move || {
                let parsed = PasswordHash::new(&hash)
                    .map_err(|_| AppError::Internal("invalid stored hash".into()))?;
                Argon2::default()
                    .verify_password(token.as_bytes(), &parsed)
                    .map_err(|_| AppError::Auth("invalid credentials".into()))
            })
            .await??;
        } else {
            check_token(token, state.config.agent_tokens.get(id))?;
        }
        Ok(Self {
            id: id.to_owned(),
            scope: scope.0,
        })
    }
}

pub(super) async fn secret_rotate_handler(
    State(state): State<Arc<AppState>>,
    agent: AuthenticatedAgent,
    Json(payload): Json<SecretRotateRequest>,
) -> Result<Json<SecretRotateResponse>, AppError> {
    if payload.new_secret.trim().is_empty() || payload.new_secret.trim() != payload.new_secret {
        return Err(AppError::BadRequest(
            "secret must be nonempty without surrounding whitespace".into(),
        ));
    }
    let password_hash = tokio::task::spawn_blocking(move || {
        let salt = SaltString::generate(&mut rand::thread_rng());
        Argon2::default()
            .hash_password(payload.new_secret.as_bytes(), &salt)
            .map(|hash| hash.to_string())
            .map_err(|e| AppError::Internal(e.to_string()))
    })
    .await??;
    let rotated_at = sqlx::query_scalar(
        "UPDATE agents SET secret_hash = $1, rotated_at = NOW() WHERE id = $2 RETURNING rotated_at",
    )
    .bind(password_hash)
    .bind(&agent.id)
    .fetch_one(&state.postgres_reader.pool())
    .await?;
    Ok(Json(SecretRotateResponse { rotated_at }))
}
