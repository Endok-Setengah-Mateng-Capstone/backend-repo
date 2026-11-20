use super::{auth::RequireGuru, exams::parse_id};
use crate::{
    csv_export::{csv_download, safe_cell},
    error::AppError,
    time::fmt_wib,
    AppState,
};
use axum::{
    extract::{Path, Query, State},
    response::Response,
    routing::get,
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::FromRow;
use std::collections::BTreeMap;
use uuid::Uuid;

pub const VIOLATIONS: [&str; 5] = [
    "APP_EXIT",
    "SPLIT_SCREEN",
    "FLOATING_PIP",
    "NOTIFICATION_PANEL",
    "COPY_PASTE",
];

pub fn is_violation(category: &str) -> bool {
    VIOLATIONS.contains(&category)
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

/// Rows for an exam (404 if it does not exist), optionally for one student; newest first unless `asc`.
async fn fetch(
    st: &AppState,
    id: &str,
    nisn: Option<&str>,
    asc: bool,
) -> Result<Vec<Row>, AppError> {
    let id = parse_id(id)?;
    let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM exams WHERE id = $1)")
        .bind(id)
        .fetch_one(&st.pool)
        .await?;
    if !exists {
        return Err(AppError::NotFound("Ujian tidak ditemukan".into()));
    }
    let order = if asc { "ASC" } else { "DESC" };
    let rows = sqlx::query_as::<_, Raw>(&format!(
        "SELECT v.id, v.started_at, v.nisn, COALESCE(s.name,'') AS name, COALESCE(s.class_name,'') AS class_name,
                v.category, v.duration_ms, v.question_no
         FROM violations v LEFT JOIN students s ON s.nisn = v.nisn
         WHERE v.exam_id = $1 AND ($2::text IS NULL OR v.nisn = $2)
         ORDER BY v.started_at {order}, v.id {order}"
    ))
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
    let mut rows = fetch(&st, &id, f.nisn.as_deref().filter(|s| !s.is_empty()), false).await?;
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
    let rows = fetch(&st, &id, Some(&nisn), true).await?;
    let (name, class_name): (String, String) =
        sqlx::query_as("SELECT name, class_name FROM students WHERE nisn = $1")
            .bind(&nisn)
            .fetch_optional(&st.pool)
            .await?
            .ok_or_else(|| AppError::NotFound("Siswa tidak ditemukan".into()))?;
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
) -> Result<Response, AppError> {
    let rows = fetch(&st, &id, None, false).await?;
    csv_download(
        &format!("review-{}.csv", parse_id(&id)?),
        &[
            "Waktu",
            "NISN",
            "Nama",
            "Kelas",
            "Kategori",
            "Pelanggaran",
            "Durasi (ms)",
            "Soal",
        ],
        rows.into_iter().map(|r| {
            vec![
                r.started_at_wib,
                safe_cell(&r.nisn),
                safe_cell(&r.name),
                safe_cell(&r.class_name),
                safe_cell(&r.category),
                if r.is_violation { "Ya" } else { "Tidak" }.into(),
                r.duration_ms.to_string(),
                r.question_no.to_string(),
            ]
        }),
    )
}

#[derive(Debug, Default, PartialEq, Eq, Clone, Copy, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ContactState {
    Terhubung,
    Terputus,
    #[default]
    TidakPernah,
}

/// `had_contact_in_window`: any presence/violation received between exam start and end.
pub fn contact_state(
    last_seen: Option<DateTime<Utc>>,
    had_contact_in_window: bool,
    now: DateTime<Utc>,
) -> ContactState {
    match last_seen {
        Some(t) if had_contact_in_window => {
            if now - t <= chrono::Duration::minutes(2) {
                ContactState::Terhubung
            } else {
                ContactState::Terputus
            }
        }
        _ => ContactState::TidakPernah,
    }
}

#[derive(FromRow, Serialize)]
#[serde(rename_all = "camelCase")]
struct LiveRow {
    nisn: String,
    name: String,
    class_name: String,
    violation_count: i64,
    last_category: Option<String>,
    #[serde(skip)]
    last_seen: Option<DateTime<Utc>>,
    #[serde(skip)]
    in_window: bool,
    #[sqlx(skip)]
    last_seen_wib: Option<String>,
    #[sqlx(skip)]
    contact: ContactState,
}

async fn live(
    _: RequireGuru,
    State(st): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, AppError> {
    let id = parse_id(&id)?;
    // Single DB clock reading per request (also the existence check).
    let now: DateTime<Utc> = sqlx::query_scalar("SELECT now() FROM exams WHERE id = $1")
        .bind(id)
        .fetch_optional(&st.pool)
        .await?
        .ok_or_else(|| AppError::NotFound("Ujian tidak ditemukan".into()))?;
    // One query: roster = union of every table with an exam row; events/presence aggregated per student.
    let mut rows = sqlx::query_as::<_, LiveRow>(
        "WITH roster AS (
           SELECT nisn FROM answers WHERE exam_id = $1
           UNION SELECT nisn FROM violations WHERE exam_id = $1
           UNION SELECT nisn FROM submissions WHERE exam_id = $1
           UNION SELECT nisn FROM exam_presence WHERE exam_id = $1
           UNION SELECT nisn FROM exam_readiness WHERE exam_id = $1)
         SELECT s.nisn, s.name, s.class_name,
                (SELECT count(*) FROM violations v WHERE v.exam_id = $1 AND v.nisn = s.nisn AND v.category = ANY($2)) AS violation_count,
                (SELECT v.category FROM violations v WHERE v.exam_id = $1 AND v.nisn = s.nisn
                 ORDER BY v.started_at DESC, v.server_received_at DESC LIMIT 1) AS last_category,
                GREATEST((SELECT max(v.server_received_at) FROM violations v WHERE v.exam_id = $1 AND v.nisn = s.nisn),
                         (SELECT p.last_seen FROM exam_presence p WHERE p.exam_id = $1 AND p.nisn = s.nisn)) AS last_seen,
                -- ponytail: presence is one row per student, so overlap with the window counts; seen only before start and after end also counts, per-heartbeat log if that matters
                (EXISTS (SELECT 1 FROM violations v WHERE v.exam_id = $1 AND v.nisn = s.nisn
                           AND v.server_received_at BETWEEN e.start_at AND e.end_at)
                 OR EXISTS (SELECT 1 FROM exam_presence p WHERE p.exam_id = $1 AND p.nisn = s.nisn
                           AND p.first_seen <= e.end_at AND p.last_seen >= e.start_at)) AS in_window
         FROM roster r JOIN students s ON s.nisn = r.nisn JOIN exams e ON e.id = $1",
    )
    .bind(id)
    .bind(&VIOLATIONS[..])
    .fetch_all(&st.pool)
    .await?;
    for r in &mut rows {
        r.last_seen_wib = r.last_seen.map(fmt_wib);
        r.contact = contact_state(r.last_seen, r.in_window, now);
    }
    // Needs-attention first (never/disconnected), then most violations, then name.
    rows.sort_by(|a, b| {
        let connected = |r: &LiveRow| r.contact == ContactState::Terhubung;
        (connected(a), -a.violation_count, &a.name, &a.nisn).cmp(&(
            connected(b),
            -b.violation_count,
            &b.name,
            &b.nisn,
        ))
    });
    Ok(Json(json!({"generatedAtWib": fmt_wib(now), "rows": rows})))
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/guru/exams/:id/live", get(live))
        .route("/api/guru/exams/:id/review", get(list))
        .route("/api/guru/exams/:id/review.csv", get(csv))
        .route("/api/guru/exams/:id/review/:nisn", get(student))
}
