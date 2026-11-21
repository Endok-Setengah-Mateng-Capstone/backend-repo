use super::{
    auth::RequireStudent,
    device::{bind_or_check, mismatch, BindResult, DeviceId},
};
use crate::{error::AppError, AppState};
use axum::{
    extract::{Path, State},
    routing::get,
    Json, Router,
};
use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;

#[derive(Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
struct ExamRow {
    exam_id: Uuid,
    title: String,
    version: i32,
    start_at: i64,
    end_at: i64,
}

async fn list(st: State<AppState>, s: RequireStudent) -> Result<Json<Vec<ExamRow>>, AppError> {
    Ok(Json(
        sqlx::query_as(
            "SELECT id AS exam_id, title, version, \
             (extract(epoch FROM start_at) * 1000)::bigint AS start_at, \
             (extract(epoch FROM end_at) * 1000)::bigint AS end_at \
             FROM exams WHERE status = 'PUBLISHED' AND (class_name IS NULL OR class_name = $1) \
             ORDER BY start_at, id",
        )
        .bind(&s.class_name)
        .fetch_all(&st.pool)
        .await?,
    ))
}

/// Verbatim latest envelope. Does not bind a device (Task 5b only checks).
async fn package(
    st: State<AppState>,
    s: RequireStudent,
    DeviceId(dev): DeviceId,
    Path(id): Path<String>,
) -> Result<Json<Value>, AppError> {
    let not_found = || AppError::NotFound("Ujian tidak ditemukan".into());
    let id: Uuid = id.parse().map_err(|_| not_found())?;
    let env: Option<Value> = sqlx::query_scalar(
        "SELECT p.envelope FROM exam_packages p JOIN exams e ON e.id = p.exam_id \
         WHERE e.id = $1 AND e.status = 'PUBLISHED' AND (e.class_name IS NULL OR e.class_name = $2) \
         ORDER BY p.version DESC LIMIT 1",
    )
    .bind(id)
    .bind(&s.class_name)
    .fetch_optional(&st.pool)
    .await?;
    let env = env.ok_or_else(not_found)?;
    let mut tx = st.pool.begin().await?;
    let r = bind_or_check(&mut tx, id, &s.nisn, &dev, false).await?;
    tx.commit().await?;
    if r == BindResult::Mismatch {
        return Err(mismatch());
    }
    Ok(Json(env))
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/exams", get(list))
        .route("/exams/:id/package", get(package))
}
