use super::auth::RequireStudent;
use crate::{error::AppError, extract::JsonBody, AppState};
use axum::{
    extract::{FromRequestParts, Path, State},
    http::{request::Parts, StatusCode},
    routing::post,
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::PgConnection;
use uuid::Uuid;

#[derive(Debug, PartialEq)]
pub enum BindResult {
    Bound,
    Same,
    Mismatch,
}

/// `X-Device-Id` header: 1-64 chars of `[A-Za-z0-9-]`, required on exam-scoped routes.
pub struct DeviceId(pub String);

#[axum::async_trait]
impl<S: Send + Sync> FromRequestParts<S> for DeviceId {
    type Rejection = AppError;
    async fn from_request_parts(p: &mut Parts, _: &S) -> Result<Self, AppError> {
        p.headers
            .get("x-device-id")
            .and_then(|v| v.to_str().ok())
            .filter(|v| {
                (1..=64).contains(&v.len())
                    && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
            .map(|v| Self(v.into()))
            .ok_or_else(|| AppError::BadRequest("Header X-Device-Id tidak valid".into()))
    }
}

pub fn mismatch() -> AppError {
    AppError::Conflict("DEVICE_MISMATCH".into())
}

/// Binds `device_id` to (exam, nisn) when `bind` and nothing is bound yet (race-safe), else compares.
/// A mismatch records one alert per (exam, nisn, device); the caller must commit it.
pub async fn bind_or_check(
    tx: &mut PgConnection,
    exam_id: Uuid,
    nisn: &str,
    device_id: &str,
    bind: bool,
) -> Result<BindResult, AppError> {
    // Selecting from `exams` makes an unknown exam a no-op instead of a foreign-key error.
    if bind
        && sqlx::query(
            "INSERT INTO device_bindings (exam_id, nisn, device_id) \
             SELECT id, $2, $3 FROM exams WHERE id = $1 ON CONFLICT DO NOTHING",
        )
        .bind(exam_id)
        .bind(nisn)
        .bind(device_id)
        .execute(&mut *tx)
        .await?
        .rows_affected()
            == 1
    {
        return Ok(BindResult::Bound);
    }
    let cur: Option<String> = sqlx::query_scalar(
        "SELECT device_id FROM device_bindings WHERE exam_id = $1 AND nisn = $2",
    )
    .bind(exam_id)
    .bind(nisn)
    .fetch_optional(&mut *tx)
    .await?;
    if cur.as_deref().is_none_or(|d| d == device_id) {
        return Ok(BindResult::Same);
    }
    sqlx::query(
        "INSERT INTO device_alerts (id, exam_id, nisn, device_id) \
         VALUES (gen_random_uuid(), $1, $2, $3) ON CONFLICT DO NOTHING",
    )
    .bind(exam_id)
    .bind(nisn)
    .bind(device_id)
    .execute(tx)
    .await?;
    Ok(BindResult::Mismatch)
}

/// Bind-or-check for one exam in its own transaction (committed so the alert survives the 409).
/// Unknown or ineligible exam -> 404.
async fn guard(
    app: &AppState,
    st: &RequireStudent,
    exam: &str,
    dev: &str,
) -> Result<Uuid, AppError> {
    let exam: Uuid = exam
        .parse()
        .map_err(|_| AppError::NotFound("Ujian tidak ditemukan".into()))?;
    let mut tx = app.pool.begin().await?;
    let ok: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM exams WHERE id = $1 AND status = 'PUBLISHED' \
         AND (class_name IS NULL OR class_name = $2))",
    )
    .bind(exam)
    .bind(&st.class_name)
    .fetch_one(&mut *tx)
    .await?;
    if !ok {
        return Err(AppError::NotFound("Ujian tidak ditemukan".into()));
    }
    let r = bind_or_check(&mut tx, exam, &st.nisn, dev, true).await?;
    tx.commit().await?;
    if r == BindResult::Mismatch {
        return Err(mismatch());
    }
    Ok(exam)
}

#[derive(Deserialize)]
struct ReadyReq {
    #[allow(dead_code)]
    version: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HeartbeatReq {
    #[allow(dead_code)]
    answered_count: i32,
}

// ponytail: Task 5b only binds/checks here; Task 5c adds readiness/presence writes.
async fn ready(
    State(app): State<AppState>,
    st: RequireStudent,
    DeviceId(dev): DeviceId,
    Path(id): Path<String>,
    JsonBody(_): JsonBody<ReadyReq>,
) -> Result<StatusCode, AppError> {
    guard(&app, &st, &id, &dev).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn heartbeat(
    State(app): State<AppState>,
    st: RequireStudent,
    DeviceId(dev): DeviceId,
    Path(id): Path<String>,
    JsonBody(_): JsonBody<HeartbeatReq>,
) -> Result<Json<Value>, AppError> {
    guard(&app, &st, &id, &dev).await?;
    Ok(Json(
        json!({"serverNowMs": chrono::Utc::now().timestamp_millis()}),
    ))
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/exams/:id/ready", post(ready))
        .route("/exams/:id/heartbeat", post(heartbeat))
}
