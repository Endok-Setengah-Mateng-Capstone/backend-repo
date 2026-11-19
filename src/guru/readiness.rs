use super::{auth::RequireGuru, exams::parse_id};
use crate::{error::AppError, AppState};
use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use serde::Serialize;

#[derive(sqlx::FromRow)]
struct Row {
    nisn: String,
    name: String,
    class_name: String,
    ready_version: Option<i32>,
    alert_device: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RowDto {
    nisn: String,
    name: String,
    class_name: String,
    status: &'static str,
    version: Option<i32>,
    alert_device_short: Option<String>,
}

#[derive(Serialize)]
struct Readiness {
    ready: usize,
    total: usize,
    rows: Vec<RowDto>,
}

async fn readiness(
    _: RequireGuru,
    State(st): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Readiness>, AppError> {
    let id = parse_id(&id)?;
    let ver: i32 = sqlx::query_scalar("SELECT version FROM exams WHERE id=$1")
        .bind(id)
        .fetch_optional(&st.pool)
        .await?
        .ok_or_else(|| AppError::NotFound("Ujian tidak ditemukan".into()))?;
    let rows = sqlx::query_as::<_, Row>(
        "SELECT s.nisn, s.name, s.class_name, r.version AS ready_version, \
         (SELECT a.device_id FROM device_alerts a WHERE a.exam_id = e.id AND a.nisn = s.nisn \
          ORDER BY a.at DESC LIMIT 1) AS alert_device \
         FROM exams e JOIN students s ON s.active AND (e.class_name IS NULL OR e.class_name = s.class_name) \
         LEFT JOIN exam_readiness r ON r.exam_id = e.id AND r.nisn = s.nisn \
         WHERE e.id = $1 ORDER BY s.name, s.nisn",
    )
    .bind(id)
    .fetch_all(&st.pool)
    .await?;
    let rows: Vec<RowDto> = rows
        .into_iter()
        .map(|r| RowDto {
            status: match r.ready_version {
                Some(v) if v == ver => "SIAP",
                Some(_) => "VERSI_LAMA",
                None => "BELUM",
            },
            version: r.ready_version,
            alert_device_short: r.alert_device.map(|d| d.chars().take(6).collect()),
            nisn: r.nisn,
            name: r.name,
            class_name: r.class_name,
        })
        .collect();
    Ok(Json(Readiness {
        ready: rows.iter().filter(|r| r.status == "SIAP").count(),
        total: rows.len(),
        rows,
    }))
}

async fn reset_device(
    _: RequireGuru,
    State(st): State<AppState>,
    Path((id, nisn)): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    sqlx::query("DELETE FROM device_bindings WHERE exam_id=$1 AND nisn=$2")
        .bind(parse_id(&id)?)
        .bind(nisn)
        .execute(&st.pool)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/guru/exams/:id/readiness", get(readiness))
        .route(
            "/api/guru/exams/:id/students/:nisn/reset-device",
            post(reset_device),
        )
}
