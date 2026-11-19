use super::auth::RequireGuru;
use crate::{csv_export::safe_cell, error::AppError, time::fmt_wib, AppState};
use axum::{
    extract::{Path, State},
    http::header,
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::FromRow;
use std::collections::{BTreeSet, HashMap};
use uuid::Uuid;

/// A question is correct only on an exact match of the correct option set; empty = wrong.
pub fn score(correct: &BTreeSet<Uuid>, selected: &BTreeSet<Uuid>) -> bool {
    !selected.is_empty() && correct == selected
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    nisn: String,
    name: String,
    class_name: String,
    correct: usize,
    total: usize,
    score_points: f64,
    max_points: f64,
    nilai: f64,
    submitted_at_wib: Option<String>,
    status: &'static str,
    violation_count: i64,
}

#[derive(FromRow)]
struct Student {
    nisn: String,
    name: String,
    class_name: String,
    submitted_at: Option<DateTime<Utc>>,
    violations: i64,
}

fn round2(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

async fn compute(st: &AppState, id: &str) -> Result<Vec<Row>, AppError> {
    let not_found = || AppError::NotFound("Ujian tidak ditemukan".into());
    let id: Uuid = id.parse().map_err(|_| not_found())?;
    let class: Option<Option<String>> =
        sqlx::query_scalar("SELECT class_name FROM exams WHERE id=$1")
            .bind(id)
            .fetch_optional(&st.pool)
            .await?;
    let class = class.ok_or_else(not_found)?;

    let questions: Vec<(Uuid, f64)> =
        sqlx::query_as("SELECT id, points::float8 FROM questions WHERE exam_id=$1")
            .bind(id)
            .fetch_all(&st.pool)
            .await?;
    let mut correct: HashMap<Uuid, BTreeSet<Uuid>> = HashMap::new();
    let opts: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT o.question_id, o.id FROM options o JOIN questions q ON q.id=o.question_id WHERE q.exam_id=$1 AND o.is_correct",
    )
    .bind(id)
    .fetch_all(&st.pool)
    .await?;
    for (q, o) in opts {
        correct.entry(q).or_default().insert(o);
    }
    let mut answers: HashMap<(String, Uuid), BTreeSet<Uuid>> = HashMap::new();
    let rows: Vec<(String, Uuid, String)> =
        sqlx::query_as("SELECT nisn, question_id, selected FROM answers WHERE exam_id=$1")
            .bind(id)
            .fetch_all(&st.pool)
            .await?;
    for (n, q, sel) in rows {
        answers.insert(
            (n, q),
            sel.split(',').filter_map(|s| s.parse().ok()).collect(),
        );
    }

    // Roster: active eligible students plus anyone with answers or a submission.
    let students: Vec<Student> = sqlx::query_as(
        "SELECT s.nisn, s.name, s.class_name, sub.submitted_at,
           (SELECT count(*) FROM violations v WHERE v.exam_id=$1 AND v.nisn=s.nisn
              AND v.category IN ('APP_EXIT','SPLIT_SCREEN','FLOATING_PIP','NOTIFICATION_PANEL','COPY_PASTE')) AS violations
         FROM students s
         LEFT JOIN submissions sub ON sub.exam_id=$1 AND sub.nisn=s.nisn
         WHERE (s.active AND ($2::text IS NULL OR s.class_name=$2))
            OR sub.nisn IS NOT NULL
            OR EXISTS (SELECT 1 FROM answers a WHERE a.exam_id=$1 AND a.nisn=s.nisn)
         ORDER BY s.name, s.nisn",
    )
    .bind(id)
    .bind(class)
    .fetch_all(&st.pool)
    .await?;

    let max_points: f64 = questions.iter().map(|(_, p)| p).sum();
    Ok(students
        .into_iter()
        .map(|s| {
            let (mut ok, mut pts) = (0, 0.0);
            for (q, p) in &questions {
                let right = answers
                    .get(&(s.nisn.clone(), *q))
                    .is_some_and(|sel| score(correct.get(q).unwrap_or(&BTreeSet::new()), sel));
                if right {
                    ok += 1;
                    pts += p;
                }
            }
            Row {
                nisn: s.nisn,
                name: s.name,
                class_name: s.class_name,
                correct: ok,
                total: questions.len(),
                score_points: pts,
                max_points,
                nilai: if max_points > 0.0 {
                    round2(pts / max_points * 100.0)
                } else {
                    0.0
                },
                submitted_at_wib: s.submitted_at.map(fmt_wib),
                status: if s.submitted_at.is_some() {
                    "SUDAH_KUMPUL"
                } else {
                    "BELUM_KUMPUL"
                },
                violation_count: s.violations,
            }
        })
        .collect())
}

async fn list(
    _: RequireGuru,
    State(st): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Vec<Row>>, AppError> {
    Ok(Json(compute(&st, &id).await?))
}

async fn csv(
    _: RequireGuru,
    State(st): State<AppState>,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let mut w = csv::Writer::from_writer(vec![]);
    let err = |e: &dyn std::fmt::Display| AppError::Internal(e.to_string());
    w.write_record([
        "NISN",
        "Nama",
        "Kelas",
        "Benar",
        "Total",
        "Poin",
        "Poin Maks",
        "Nilai",
        "Dikumpulkan",
        "Status",
        "Pelanggaran",
    ])
    .map_err(|e| err(&e))?;
    for r in compute(&st, &id).await? {
        w.write_record(
            [
                r.nisn,
                r.name,
                r.class_name,
                r.correct.to_string(),
                r.total.to_string(),
                r.score_points.to_string(),
                r.max_points.to_string(),
                r.nilai.to_string(),
                r.submitted_at_wib.unwrap_or_default(),
                r.status.into(),
                r.violation_count.to_string(),
            ]
            .map(|c| safe_cell(&c)),
        )
        .map_err(|e| err(&e))?;
    }
    let body = w.into_inner().map_err(|e| err(&e))?;
    Ok(([(header::CONTENT_TYPE, "text/csv; charset=utf-8")], body).into_response())
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/guru/exams/:id/results", get(list))
        .route("/api/guru/exams/:id/results.csv", get(csv))
}
