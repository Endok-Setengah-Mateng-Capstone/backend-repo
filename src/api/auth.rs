use super::dto::{LoginReq, LoginRes, TimeRes};
use crate::{
    error::AppError,
    extract::JsonBody,
    guru::auth::{dummy_hash, session_key, verify_password},
    AppState,
};
use axum::{
    extract::{FromRequestParts, State},
    http::{header, request::Parts},
    routing::{get, post},
    Json, Router,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use rand::RngExt;

const MAX_FAILS: i64 = 5;

pub struct RequireStudent {
    pub nisn: String,
    pub class_name: String,
}

fn unauth() -> AppError {
    AppError::Unauthorized("Silakan login terlebih dahulu".into())
}

fn inactive() -> AppError {
    AppError::Forbidden("Akun tidak aktif".into())
}

#[axum::async_trait]
impl FromRequestParts<AppState> for RequireStudent {
    type Rejection = AppError;
    async fn from_request_parts(p: &mut Parts, st: &AppState) -> Result<Self, AppError> {
        let token = p
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .ok_or_else(unauth)?;
        let row: Option<(String, String, bool)> = sqlx::query_as(
            "SELECT s.nisn, s.class_name, s.active FROM student_sessions t \
             JOIN students s ON s.nisn = t.nisn WHERE t.token_hash = $1 AND t.expires_at > now()",
        )
        .bind(session_key(token.trim()))
        .fetch_optional(&st.pool)
        .await?;
        match row.ok_or_else(unauth)? {
            (_, _, false) => Err(inactive()),
            (nisn, class_name, true) => Ok(Self { nisn, class_name }),
        }
    }
}

/// True after 5 failed attempts for this NISN in the last 10 minutes.
pub async fn is_locked(db: impl sqlx::PgExecutor<'_>, nisn: &str) -> Result<bool, AppError> {
    let n: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM login_attempts          WHERE nisn = $1 AND NOT ok AND at > now() - interval '10 minutes'",
    )
    .bind(nisn)
    .fetch_one(db)
    .await?;
    Ok(n >= MAX_FAILS)
}

fn bad_credentials() -> AppError {
    AppError::Unauthorized("NISN atau password salah".into())
}

async fn login(
    State(st): State<AppState>,
    JsonBody(req): JsonBody<LoginReq>,
) -> Result<Json<LoginRes>, AppError> {
    // Trust boundary: reject malformed input before any query or argon2 work.
    if !(1..=20).contains(&req.nisn.len())
        || !req.nisn.bytes().all(|b| b.is_ascii_digit())
        || req.password.len() > 256
    {
        return Err(bad_credentials());
    }
    // One transaction per NISN (advisory lock) makes check + verify + record atomic,
    // so parallel requests cannot slip past the throttle.
    let mut tx = st.pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(&req.nisn)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "DELETE FROM login_attempts WHERE nisn = $1 AND at < now() - interval '10 minutes'",
    )
    .bind(&req.nisn)
    .execute(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM student_sessions WHERE nisn = $1 AND expires_at < now()")
        .bind(&req.nisn)
        .execute(&mut *tx)
        .await?;
    if is_locked(&mut *tx, &req.nisn).await? {
        tx.commit().await?;
        return Err(AppError::TooManyRequests(
            "Terlalu banyak percobaan, coba lagi nanti".into(),
        ));
    }
    let row: Option<(String, String, bool)> =
        sqlx::query_as("SELECT name, password_hash, active FROM students WHERE nisn = $1")
            .bind(&req.nisn)
            .fetch_optional(&mut *tx)
            .await?;
    // Unknown NISN verifies against a dummy hash: same timing, same 401.
    let hash = row.as_ref().map_or_else(|| dummy_hash(), |r| r.1.as_str());
    let ok = verify_password(&req.password, hash);
    sqlx::query("INSERT INTO login_attempts (nisn, ok) VALUES ($1, $2)")
        .bind(&req.nisn)
        .bind(ok && row.is_some())
        .execute(&mut *tx)
        .await?;
    let (name, _, active) = match row {
        Some(r) if ok => r,
        _ => {
            tx.commit().await?;
            return Err(bad_credentials());
        }
    };
    if !active {
        tx.commit().await?;
        return Err(inactive());
    }
    let mut raw = [0u8; 32];
    rand::rng().fill(&mut raw[..]);
    let token = URL_SAFE_NO_PAD.encode(raw);
    sqlx::query(
        "INSERT INTO student_sessions (token_hash, nisn, expires_at)          VALUES ($1, $2, now() + interval '14 days')",
    )
    .bind(session_key(&token))
    .bind(&req.nisn)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(LoginRes {
        session_token: token,
        nisn: req.nisn,
        name,
    }))
}

async fn server_time(_: RequireStudent) -> Json<TimeRes> {
    Json(TimeRes {
        server_now_ms: chrono::Utc::now().timestamp_millis(),
    })
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/auth/login", post(login))
        .route("/time", get(server_time))
}
