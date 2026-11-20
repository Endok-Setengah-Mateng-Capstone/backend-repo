use super::{
    auth::RequireGuru,
    exams::{fetch, parse_id},
};
use crate::{
    crypto::{seal, EnvelopeMeta, ExamContent, OptionContent, QuestionContent, QuestionType},
    error::AppError,
    AppState,
};
use axum::{
    body::Bytes,
    extract::{Path, State},
    routing::post,
    Json, Router,
};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use chrono::{DateTime, Utc};
use rand::RngExt;
use serde::Deserialize;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

const ALPHABET: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";

pub fn generate_token() -> String {
    let mut rng = rand::rng();
    (0..12)
        .map(|_| ALPHABET[rng.random_range(0..ALPHABET.len())] as char)
        .collect()
}

type QRow = (Uuid, i32, String, String, f64, Option<Vec<u8>>);

type ExamMeta = (
    String,
    DateTime<Utc>,
    DateTime<Utc>,
    Option<String>,
    i32,
    bool,
    bool,
);

fn invalid<T>(m: String) -> Result<T, AppError> {
    Err(AppError::Unprocessable(m))
}

/// Locks the exam row and returns its status (`None` = no such exam).
pub(super) async fn lock_exam(tx: &mut PgConnection, id: Uuid) -> Result<Option<String>, AppError> {
    Ok(
        sqlx::query_scalar("SELECT status FROM exams WHERE id=$1 FOR UPDATE")
            .bind(id)
            .fetch_optional(tx)
            .await?,
    )
}

/// Validates, seals and stores package `version + 1`, then marks the exam PUBLISHED.
/// The caller must hold the exam row lock (`lock_exam`) inside the same transaction.
/// `new_token` forces that token; otherwise the existing one is kept (generated if none).
pub(super) async fn republish(
    tx: &mut PgConnection,
    id: Uuid,
    new_token: Option<String>,
) -> Result<i32, AppError> {
    let (title, start, end, token, version, sq, so): ExamMeta = sqlx::query_as(
        "SELECT title, start_at, end_at, token, version, shuffle_questions, shuffle_options \
         FROM exams WHERE id=$1",
    )
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    let qs: Vec<QRow> = sqlx::query_as(
        "SELECT id, no, text, qtype, points::float8, image FROM questions \
             WHERE exam_id=$1 ORDER BY no",
    )
    .bind(id)
    .fetch_all(&mut *tx)
    .await?;
    if qs.is_empty() {
        return invalid("Ujian belum punya soal".into());
    }
    let opts: Vec<(Uuid, Uuid, String, bool)> = sqlx::query_as(
        "SELECT o.question_id, o.id, o.text, o.is_correct FROM options o \
         JOIN questions q ON q.id=o.question_id WHERE q.exam_id=$1 ORDER BY o.ord",
    )
    .bind(id)
    .fetch_all(&mut *tx)
    .await?;
    let mut questions = vec![];
    for (qid, no, text, qtype, points, image) in qs {
        let mine: Vec<_> = opts.iter().filter(|o| o.0 == qid).collect();
        let correct = mine.iter().filter(|o| o.3).count();
        let qtype = match qtype.as_str() {
            "SINGLE" if correct == 1 => QuestionType::SINGLE,
            "MULTI" if correct >= 1 => QuestionType::MULTI,
            _ => return invalid(format!("Soal no {no} belum punya kunci jawaban yang valid")),
        };
        questions.push(QuestionContent {
            id: qid.to_string(),
            no,
            text,
            qtype,
            points,
            options: mine
                .iter()
                .map(|o| OptionContent {
                    id: o.1.to_string(),
                    text: o.2.clone(),
                })
                .collect(),
            image_b64: image.map(|b| B64.encode(b)),
        });
    }
    if end <= start {
        return invalid("Waktu selesai harus setelah waktu mulai".into());
    }
    let token = new_token.or(token).unwrap_or_else(generate_token);
    let env = seal(
        &ExamContent {
            questions,
            shuffle_questions: sq,
            shuffle_options: so,
        },
        &token,
        EnvelopeMeta {
            exam_id: id.to_string(),
            title,
            start_at: start.timestamp_millis(),
            end_at: end.timestamp_millis(),
        },
    );
    let version = version + 1;
    sqlx::query("INSERT INTO exam_packages (exam_id, version, envelope) VALUES ($1,$2,$3)")
        .bind(id)
        .bind(version)
        .bind(serde_json::to_value(env).expect("Envelope serializes"))
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE exams SET status='PUBLISHED', version=$2, token=$3 WHERE id=$1")
        .bind(id)
        .bind(version)
        .bind(token)
        .execute(&mut *tx)
        .await?;
    Ok(version)
}

/// Publishes (or re-publishes) the exam and returns the new version.
pub async fn publish(pool: &PgPool, id: Uuid) -> Result<i32, AppError> {
    run(pool, id, None, false).await
}

#[derive(Deserialize, Default)]
struct TokenReq {
    token: Option<String>,
}

/// Optional JSON body `{"token": "..."}`; empty body or blank token means "none".
/// Custom tokens: 6-32 printable ASCII characters without spaces, case-sensitive.
fn parse_token(body: &Bytes) -> Result<Option<String>, AppError> {
    let bad = || AppError::Unprocessable("Token harus 6 sampai 32 karakter tanpa spasi".into());
    let req: TokenReq = if body.is_empty() {
        Default::default()
    } else {
        serde_json::from_slice(body).map_err(|_| bad())?
    };
    let Some(t) = req
        .token
        .map(|t| t.trim().to_owned())
        .filter(|t| !t.is_empty())
    else {
        return Ok(None);
    };
    if (6..=32).contains(&t.len()) && t.bytes().all(|b| b.is_ascii_graphic()) {
        Ok(Some(t))
    } else {
        Err(bad())
    }
}

async fn run(
    pool: &PgPool,
    id: Uuid,
    new_token: Option<String>,
    only_published: bool,
) -> Result<i32, AppError> {
    let mut tx = pool.begin().await?;
    match lock_exam(&mut tx, id).await?.as_deref() {
        None => return Err(AppError::NotFound("Ujian tidak ditemukan".into())),
        Some("DRAFT") if only_published => {
            return Err(AppError::Conflict("Ujian belum diterbitkan".into()))
        }
        _ => {}
    }
    let v = republish(&mut tx, id, new_token).await?;
    tx.commit().await?;
    Ok(v)
}

async fn publish_route(
    _: RequireGuru,
    State(st): State<AppState>,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Json<super::exams::ExamDto>, AppError> {
    let id = parse_id(&id)?;
    run(&st.pool, id, parse_token(&body)?, false).await?;
    Ok(Json(fetch(&st, id).await?))
}

async fn regenerate(
    _: RequireGuru,
    State(st): State<AppState>,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Json<super::exams::ExamDto>, AppError> {
    let id = parse_id(&id)?;
    let token = parse_token(&body)?.unwrap_or_else(generate_token);
    run(&st.pool, id, Some(token), true).await?;
    Ok(Json(fetch(&st, id).await?))
}

async fn unpublish(
    _: RequireGuru,
    State(st): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<super::exams::ExamDto>, AppError> {
    let id = parse_id(&id)?;
    sqlx::query("UPDATE exams SET status='DRAFT' WHERE id=$1")
        .bind(id)
        .execute(&st.pool)
        .await?;
    Ok(Json(fetch(&st, id).await?)) // 404 if absent
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/guru/exams/:id/publish", post(publish_route))
        .route("/api/guru/exams/:id/regenerate-token", post(regenerate))
        .route("/api/guru/exams/:id/unpublish", post(unpublish))
}
