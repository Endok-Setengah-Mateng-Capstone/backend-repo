use super::auth::RequireStudent;
use crate::{error::AppError, extract::JsonBody, AppState};
use axum::{
    extract::{FromRequestParts, Path, State},
    http::{request::Parts, StatusCode},
    routing::{get, post},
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
    version: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HeartbeatReq {
    answered_count: i32,
}

fn non_negative(n: i32, what: &str) -> Result<(), AppError> {
    if n < 0 {
        return Err(AppError::Unprocessable(format!(
            "{what} tidak boleh negatif"
        )));
    }
    Ok(())
}

// ponytail: readiness/presence handlers live here next to `guard` instead of a separate presence.rs.
async fn ready(
    State(app): State<AppState>,
    st: RequireStudent,
    DeviceId(dev): DeviceId,
    Path(id): Path<String>,
    JsonBody(req): JsonBody<ReadyReq>,
) -> Result<StatusCode, AppError> {
    non_negative(req.version, "version")?;
    let exam = guard(&app, &st, &id, &dev).await?;
    sqlx::query(
        "INSERT INTO exam_readiness (exam_id, nisn, version, device_id) VALUES ($1,$2,$3,$4) \
         ON CONFLICT (exam_id, nisn) DO UPDATE \
         SET version = EXCLUDED.version, device_id = EXCLUDED.device_id, ready_at = now()",
    )
    .bind(exam)
    .bind(&st.nisn)
    .bind(req.version)
    .bind(&dev)
    .execute(&app.pool)
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn heartbeat(
    State(app): State<AppState>,
    st: RequireStudent,
    DeviceId(dev): DeviceId,
    Path(id): Path<String>,
    JsonBody(req): JsonBody<HeartbeatReq>,
) -> Result<Json<Value>, AppError> {
    non_negative(req.answered_count, "answeredCount")?;
    let exam = guard(&app, &st, &id, &dev).await?;
    sqlx::query(
        "INSERT INTO exam_presence (exam_id, nisn, answered_count) VALUES ($1,$2,$3) \
         ON CONFLICT (exam_id, nisn) DO UPDATE \
         SET last_seen = now(), answered_count = EXCLUDED.answered_count",
    )
    .bind(exam)
    .bind(&st.nisn)
    .bind(req.answered_count)
    .execute(&app.pool)
    .await?;
    Ok(Json(
        json!({"serverNowMs": chrono::Utc::now().timestamp_millis()}),
    ))
}

/// Restore for a reinstalled/second app: the session student's own answers. Checks the device, never binds.
async fn my_answers(
    State(app): State<AppState>,
    st: RequireStudent,
    DeviceId(dev): DeviceId,
    Path(id): Path<String>,
) -> Result<Json<Value>, AppError> {
    let not_found = || AppError::NotFound("Ujian tidak ditemukan".into());
    let exam: Uuid = id.parse().map_err(|_| not_found())?;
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
        return Err(not_found());
    }
    let r = bind_or_check(&mut tx, exam, &st.nisn, &dev, false).await?;
    tx.commit().await?;
    if r == BindResult::Mismatch {
        return Err(mismatch());
    }
    let rows: Vec<(Uuid, String, i64)> = sqlx::query_as(
        "SELECT question_id, selected, (extract(epoch FROM answered_at) * 1000)::bigint \
         FROM answers WHERE exam_id = $1 AND nisn = $2 ORDER BY question_id",
    )
    .bind(exam)
    .bind(&st.nisn)
    .fetch_all(&app.pool)
    .await?;
    let submitted: Option<i64> = sqlx::query_scalar(
        "SELECT (extract(epoch FROM submitted_at) * 1000)::bigint FROM submissions \
         WHERE exam_id = $1 AND nisn = $2",
    )
    .bind(exam)
    .bind(&st.nisn)
    .fetch_optional(&app.pool)
    .await?;
    let answers: Vec<Value> = rows
        .into_iter()
        .map(|(q, sel, at)| {
            let selected: Vec<&str> = sel.split(',').filter(|s| !s.is_empty()).collect();
            json!({"questionId": q, "selected": selected, "answeredAt": at})
        })
        .collect();
    Ok(Json(json!({"answers": answers, "submittedAt": submitted})))
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/exams/:id/ready", post(ready))
        .route("/exams/:id/heartbeat", post(heartbeat))
        .route("/exams/:id/my-answers", get(my_answers))
}
