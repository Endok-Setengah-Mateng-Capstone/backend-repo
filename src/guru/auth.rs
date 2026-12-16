use crate::{error::AppError, extract::JsonBody, AppState};
use argon2::{
    password_hash::{phc::PasswordHash, PasswordHasher, PasswordVerifier},
    Argon2,
};
use axum::{
    extract::{FromRequestParts, State},
    http::{header, request::Parts, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use rand::RngExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use std::sync::OnceLock;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Role {
    #[serde(rename = "ADMIN")]
    Admin,
    #[serde(rename = "GURU")]
    Guru,
}

impl Role {
    fn parse(s: &str) -> Self {
        if s == "ADMIN" {
            Self::Admin
        } else {
            Self::Guru
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct CurrentUser {
    pub id: Uuid,
    pub name: String,
    pub role: Role,
}

pub fn hash_password(p: &str) -> Result<String, AppError> {
    Argon2::default()
        .hash_password(p.as_bytes())
        .map(|h| h.to_string())
        .map_err(|e| AppError::Internal(e.to_string()))
}

pub fn verify_password(p: &str, hash: &str) -> bool {
    PasswordHash::new(hash)
        .is_ok_and(|h| Argon2::default().verify_password(p.as_bytes(), &h).is_ok())
}

/// Hash verified for unknown accounts so timing does not reveal valid usernames/NISNs.
pub fn dummy_hash() -> &'static str {
    static DUMMY: OnceLock<String> = OnceLock::new();
    DUMMY.get_or_init(|| hash_password("dummy").unwrap_or_default())
}

/// Sessions are stored as sha256(cookie value), so a DB leak does not yield usable cookies.
pub fn session_key(cookie_value: &str) -> String {
    Sha256::digest(cookie_value.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn cookie_value(parts: &Parts) -> Option<String> {
    parts
        .headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|s| s.split(';'))
        .find_map(|kv| kv.trim().strip_prefix("session=").map(str::to_owned))
}

fn unauth() -> AppError {
    AppError::Unauthorized("Silakan login terlebih dahulu".into())
}

#[axum::async_trait]
impl FromRequestParts<AppState> for CurrentUser {
    type Rejection = AppError;
    async fn from_request_parts(p: &mut Parts, st: &AppState) -> Result<Self, AppError> {
        let sid = cookie_value(p).ok_or_else(unauth)?;
        let row: Option<(Uuid, String, String)> = sqlx::query_as(
            "SELECT u.id, u.name, u.role FROM sessions s JOIN users u ON u.id = s.user_id \
             WHERE s.id = $1 AND s.expires_at > now() AND u.active",
        )
        .bind(session_key(&sid))
        .fetch_optional(&st.pool)
        .await?;
        let (id, name, role) = row.ok_or_else(unauth)?;
        Ok(Self {
            id,
            name,
            role: Role::parse(&role),
        })
    }
}

/// Any logged-in user (Guru or Admin).
pub struct RequireGuru(pub CurrentUser);
/// Admin only; Guru gets 403.
pub struct RequireAdmin(pub CurrentUser);

#[axum::async_trait]
impl FromRequestParts<AppState> for RequireGuru {
    type Rejection = AppError;
    async fn from_request_parts(p: &mut Parts, st: &AppState) -> Result<Self, AppError> {
        CurrentUser::from_request_parts(p, st).await.map(Self)
    }
}

#[axum::async_trait]
impl FromRequestParts<AppState> for RequireAdmin {
    type Rejection = AppError;
    async fn from_request_parts(p: &mut Parts, st: &AppState) -> Result<Self, AppError> {
        let u = CurrentUser::from_request_parts(p, st).await?;
        if u.role != Role::Admin {
            return Err(AppError::Forbidden("Hanya admin yang boleh".into()));
        }
        Ok(Self(u))
    }
}

/// Creates the admin account when the users table is empty.
pub async fn seed_admin(pool: &PgPool, username: &str, password: &str) -> Result<(), AppError> {
    sqlx::query(
        "INSERT INTO users (id, username, name, role, password_hash) \
         SELECT $1, $2, 'Administrator', 'ADMIN', $3 WHERE NOT EXISTS (SELECT 1 FROM users)",
    )
    .bind(Uuid::new_v4())
    .bind(username)
    .bind(hash_password(password)?)
    .execute(pool)
    .await?;
    Ok(())
}

#[derive(Deserialize)]
struct LoginReq {
    username: String,
    password: String,
}

fn set_cookie(st: &AppState, value: &str, max_age: u32) -> String {
    let secure = if st.cfg.cookie_secure { "; Secure" } else { "" };
    format!("session={value}; HttpOnly; SameSite=Strict; Path=/; Max-Age={max_age}{secure}")
}

async fn login(
    State(st): State<AppState>,
    JsonBody(req): JsonBody<LoginReq>,
) -> Result<Response, AppError> {
    let row: Option<(Uuid, String, String, String, bool)> = sqlx::query_as(
        "SELECT id, name, role, password_hash, active FROM users WHERE username = $1",
    )
    .bind(&req.username)
    .fetch_optional(&st.pool)
    .await?;
    // Unknown user verifies against a dummy hash so timing does not reveal valid usernames.
    let hash = row
        .as_ref()
        .map(|r| r.3.as_str())
        .unwrap_or_else(|| dummy_hash());
    let ok = verify_password(&req.password, hash);
    let (id, name, role, _, active) = match row {
        Some(r) if ok => r,
        _ => {
            return Err(AppError::Unprocessable(
                "Username atau password salah".into(),
            ))
        }
    };
    // Only revealed after a correct password, so it does not help guess usernames.
    if !active {
        return Err(AppError::Unprocessable(
            "Akun dinonaktifkan, hubungi admin".into(),
        ));
    }
    let mut raw = [0u8; 32];
    rand::rng().fill(&mut raw[..]);
    let sid = URL_SAFE_NO_PAD.encode(raw);
    sqlx::query(
        "INSERT INTO sessions (id, user_id, expires_at) VALUES ($1, $2, now() + interval '12 hours')",
    )
    .bind(session_key(&sid))
    .bind(id)
    .execute(&st.pool)
    .await?;
    Ok((
        [(header::SET_COOKIE, set_cookie(&st, &sid, 12 * 3600))],
        Json(CurrentUser {
            id,
            name,
            role: Role::parse(&role),
        }),
    )
        .into_response())
}

async fn logout(State(st): State<AppState>, parts: Parts) -> Result<Response, AppError> {
    if let Some(sid) = cookie_value(&parts) {
        sqlx::query("DELETE FROM sessions WHERE id = $1")
            .bind(session_key(&sid))
            .execute(&st.pool)
            .await?;
    }
    Ok((
        StatusCode::NO_CONTENT,
        [(header::SET_COOKIE, set_cookie(&st, "", 0))],
    )
        .into_response())
}

async fn me(RequireGuru(u): RequireGuru) -> Json<CurrentUser> {
    Json(u)
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/guru/login", post(login))
        .route("/api/guru/logout", post(logout))
        .route("/api/guru/me", get(me))
}
