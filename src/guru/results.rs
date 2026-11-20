use super::{auth::RequireGuru, review::VIOLATIONS};
use crate::{
    csv_export::{csv_download, safe_cell},
    error::AppError,
    time::fmt_wib,
    AppState,
};
use axum::{
    extract::{Path, State},
    response::Response,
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
    no_contact_during_exam: bool,
    clock_unverified_count: i64,
}

#[derive(FromRow)]
struct Student {
    nisn: String,
    name: String,
    class_name: String,
    submitted_at: Option<DateTime<Utc>>,
    violations: i64,
    no_contact: bool,
    clock_unverified: i64,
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
            // Any unparsable token makes the whole selection wrong (empty set never scores).
            sel.split(',')
                .map(|s| s.parse().ok())
                .collect::<Option<_>>()
                .unwrap_or_default(),
        );
    }

    // Roster: active eligible students plus anyone with answers or a submission.
    let students: Vec<Student> = sqlx::query_as(
        "SELECT s.nisn, s.name, s.class_name, sub.submitted_at,
           (SELECT count(*) FROM violations v WHERE v.exam_id=$1 AND v.nisn=s.nisn
              AND v.category = ANY($3)) AS violations,
           -- ponytail: overlap of the single presence row with the window; seen only before start and after end also counts
           NOT (EXISTS (SELECT 1 FROM violations v WHERE v.exam_id=$1 AND v.nisn=s.nisn AND v.server_received_at BETWEEN e.start_at AND e.end_at)
             OR EXISTS (SELECT 1 FROM exam_presence p WHERE p.exam_id=$1 AND p.nisn=s.nisn AND p.first_seen<=e.end_at AND p.last_seen>=e.start_at)) AS no_contact,
           (SELECT count(*) FROM violations v WHERE v.exam_id=$1 AND v.nisn=s.nisn AND v.category='CLOCK_UNVERIFIED') AS clock_unverified
         FROM students s JOIN exams e ON e.id=$1
         LEFT JOIN submissions sub ON sub.exam_id=$1 AND sub.nisn=s.nisn
         WHERE (s.active AND ($2::text IS NULL OR s.class_name=$2))
            OR sub.nisn IS NOT NULL
            OR EXISTS (SELECT 1 FROM answers a WHERE a.exam_id=$1 AND a.nisn=s.nisn)
         ORDER BY s.name, s.nisn",
    )
    .bind(id)
    .bind(class)
    .bind(&VIOLATIONS[..])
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
                score_points: round2(pts),
                max_points: round2(max_points),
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
                no_contact_during_exam: s.no_contact,
                clock_unverified_count: s.clock_unverified,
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
    let rows = compute(&st, &id).await?;
    csv_download(
        &format!("hasil-{id}.csv"),
        &[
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
        ],
        rows.into_iter().map(|r| {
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
            .map(|c| safe_cell(&c))
            .into()
        }),
    )
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/guru/exams/:id/results", get(list))
        .route("/api/guru/exams/:id/results.csv", get(csv))
}
