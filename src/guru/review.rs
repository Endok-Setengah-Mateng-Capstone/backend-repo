use super::{auth::RequireGuru, exams::parse_id};
use crate::{csv_export::safe_cell, error::AppError, time::fmt_wib, AppState};
use axum::{
    extract::{Path, Query, State},
    http::header,
    response::IntoResponse,
    routing::get,
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::FromRow;
use std::collections::BTreeMap;
use uuid::Uuid;

pub fn is_violation(category: &str) -> bool {
    matches!(
        category,
        "APP_EXIT" | "SPLIT_SCREEN" | "FLOATING_PIP" | "NOTIFICATION_PANEL" | "COPY_PASTE"
    )
}

#[derive(FromRow)]
struct Raw {
    id: Uuid,
    started_at: DateTime<Utc>,
    nisn: String,
    name: String,
    class_name: String,
    category: String,
    duration_ms: i64,
    question_no: i32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    id: Uuid,
    started_at_wib: String,
    nisn: String,
    name: String,
    class_name: String,
    category: String,
    is_violation: bool,
    duration_ms: i64,
    question_no: i32,
}

impl From<Raw> for Row {
    fn from(r: Raw) -> Self {
        Row {
            id: r.id,
            started_at_wib: fmt_wib(r.started_at),
            nisn: r.nisn,
            name: r.name,
            class_name: r.class_name,
            is_violation: is_violation(&r.category),
            category: r.category,
            duration_ms: r.duration_ms,
            question_no: r.question_no,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Filter {
    nisn: Option<String>,
    category: Option<String>,
    only_violations: Option<String>,
}

/// Rows for an exam (404 if it does not exist), optionally for one student, newest first.
async fn fetch(st: &AppState, id: &str, nisn: Option<&str>) -> Result<Vec<Row>, AppError> {
    let id = parse_id(id)?;
    let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM exams WHERE id = $1)")
        .bind(id)
        .fetch_one(&st.pool)
        .await?;
    if !exists {
        return Err(AppError::NotFound("Ujian tidak ditemukan".into()));
    }
    let rows = sqlx::query_as::<_, Raw>(
        "SELECT v.id, v.started_at, v.nisn, COALESCE(s.name,'') AS name, COALESCE(s.class_name,'') AS class_name,
                v.category, v.duration_ms, v.question_no
         FROM violations v LEFT JOIN students s ON s.nisn = v.nisn
         WHERE v.exam_id = $1 AND ($2::text IS NULL OR v.nisn = $2)
         ORDER BY v.started_at DESC, v.id",
    )
    .bind(id)
    .bind(nisn)
    .fetch_all(&st.pool)
    .await?;
    Ok(rows.into_iter().map(Row::from).collect())
}

async fn list(
    _: RequireGuru,
    State(st): State<AppState>,
    Path(id): Path<String>,
    Query(f): Query<Filter>,
) -> Result<Json<Vec<Row>>, AppError> {
    let only = f.only_violations.as_deref() == Some("1");
    let mut rows = fetch(&st, &id, f.nisn.as_deref().filter(|s| !s.is_empty())).await?;
    rows.retain(|r| {
        (!only || r.is_violation)
            && f.category
                .as_deref()
                .is_none_or(|c| c.is_empty() || c == r.category)
    });
    Ok(Json(rows))
}

async fn student(
    _: RequireGuru,
    State(st): State<AppState>,
    Path((id, nisn)): Path<(String, String)>,
) -> Result<Json<Value>, AppError> {
    let mut rows = fetch(&st, &id, Some(&nisn)).await?;
    let (name, class_name): (String, String) =
        sqlx::query_as("SELECT name, class_name FROM students WHERE nisn = $1")
            .bind(&nisn)
            .fetch_optional(&st.pool)
            .await?
            .ok_or_else(|| AppError::NotFound("Siswa tidak ditemukan".into()))?;
    rows.reverse();
    let mut counts = BTreeMap::<&str, u32>::new();
    for r in &rows {
        *counts.entry(r.category.as_str()).or_default() += 1;
    }
    Ok(Json(
        json!({"nisn": nisn, "name": name, "className": class_name, "counts": counts, "timeline": rows}),
    ))
}

async fn csv(
    _: RequireGuru,
    State(st): State<AppState>,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, AppError> {
    let rows = fetch(&st, &id, None).await?;
    let fail = || AppError::Unprocessable("Gagal membuat CSV".into());
    let mut w = csv::Writer::from_writer(vec![]);
    w.write_record([
        "Waktu",
        "NISN",
        "Nama",
        "Kelas",
        "Kategori",
        "Pelanggaran",
        "Durasi (ms)",
        "Soal",
    ])
    .map_err(|_| fail())?;
    for r in rows {
        w.write_record([
            r.started_at_wib,
            safe_cell(&r.nisn),
            safe_cell(&r.name),
            safe_cell(&r.class_name),
            safe_cell(&r.category),
            if r.is_violation { "Ya" } else { "Tidak" }.into(),
            r.duration_ms.to_string(),
            r.question_no.to_string(),
        ])
        .map_err(|_| fail())?;
    }
    let body = w.into_inner().map_err(|_| fail())?;
    Ok(([(header::CONTENT_TYPE, "text/csv; charset=utf-8")], body))
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/guru/exams/:id/review", get(list))
        .route("/api/guru/exams/:id/review.csv", get(csv))
        .route("/api/guru/exams/:id/review/:nisn", get(student))
}
