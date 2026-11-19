use super::auth::RequireGuru;
use crate::{
    error::AppError,
    extract::JsonBody,
    time::{fmt_wib, form_wib, wib_to_utc},
    AppState,
};
use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::get,
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExamReq {
    title: String,
    #[serde(default)]
    subject: String,
    start: String,
    end: String,
    #[serde(default)]
    shuffle_questions: bool,
    #[serde(default)]
    shuffle_options: bool,
    class_name: Option<String>,
}

#[derive(sqlx::FromRow)]
struct ExamRow {
    id: Uuid,
    title: String,
    subject: String,
    start_at: DateTime<Utc>,
    end_at: DateTime<Utc>,
    status: String,
    version: i32,
    token: Option<String>,
    shuffle_questions: bool,
    shuffle_options: bool,
    class_name: Option<String>,
    question_count: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExamDto {
    id: Uuid,
    title: String,
    subject: String,
    start: String,
    end: String,
    start_at: i64,
    end_at: i64,
    start_wib: String,
    end_wib: String,
    status: String,
    version: i32,
    token: Option<String>,
    shuffle_questions: bool,
    shuffle_options: bool,
    class_name: Option<String>,
    question_count: i64,
}

impl From<ExamRow> for ExamDto {
    fn from(r: ExamRow) -> Self {
        Self {
            id: r.id,
            title: r.title,
            subject: r.subject,
            start: form_wib(r.start_at),
            end: form_wib(r.end_at),
            start_at: r.start_at.timestamp_millis(),
            end_at: r.end_at.timestamp_millis(),
            start_wib: fmt_wib(r.start_at),
            end_wib: fmt_wib(r.end_at),
            status: r.status,
            version: r.version,
            token: r.token,
            shuffle_questions: r.shuffle_questions,
            shuffle_options: r.shuffle_options,
            class_name: r.class_name,
            question_count: r.question_count,
        }
    }
}

const SELECT: &str = "SELECT e.id, e.title, e.subject, e.start_at, e.end_at, e.status, e.version, \
    e.token, e.shuffle_questions, e.shuffle_options, e.class_name, \
    (SELECT count(*) FROM questions q WHERE q.exam_id = e.id) AS question_count FROM exams e";

fn not_found() -> AppError {
    AppError::NotFound("Ujian tidak ditemukan".into())
}

pub(super) fn parse_id(id: &str) -> Result<Uuid, AppError> {
    id.parse().map_err(|_| not_found())
}

async fn fetch(st: &AppState, id: Uuid) -> Result<ExamDto, AppError> {
    sqlx::query_as::<_, ExamRow>(&format!("{SELECT} WHERE e.id = $1"))
        .bind(id)
        .fetch_optional(&st.pool)
        .await?
        .map(Into::into)
        .ok_or_else(not_found)
}

/// Validated `(title, start, end, class_name)`.
#[allow(clippy::type_complexity)]
fn validate(
    r: &ExamReq,
) -> Result<(String, DateTime<Utc>, DateTime<Utc>, Option<String>), AppError> {
    let title = r.title.trim();
    if title.is_empty() {
        return Err(AppError::Unprocessable("Judul wajib diisi".into()));
    }
    let (s, e) = (wib_to_utc(&r.start)?, wib_to_utc(&r.end)?);
    if e <= s {
        return Err(AppError::Unprocessable(
            "Waktu selesai harus setelah waktu mulai".into(),
        ));
    }
    let class = r
        .class_name
        .as_deref()
        .map(str::trim)
        .filter(|c| !c.is_empty());
    Ok((title.to_owned(), s, e, class.map(str::to_owned)))
}

async fn list(_: RequireGuru, State(st): State<AppState>) -> Result<Json<Vec<ExamDto>>, AppError> {
    let rows = sqlx::query_as::<_, ExamRow>(&format!("{SELECT} ORDER BY e.start_at DESC"))
        .fetch_all(&st.pool)
        .await?;
    Ok(Json(rows.into_iter().map(Into::into).collect()))
}

async fn create(
    RequireGuru(u): RequireGuru,
    State(st): State<AppState>,
    JsonBody(r): JsonBody<ExamReq>,
) -> Result<(StatusCode, Json<ExamDto>), AppError> {
    let (title, s, e, class) = validate(&r)?;
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO exams (id, title, subject, start_at, end_at, created_by, shuffle_questions, \
         shuffle_options, class_name) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)",
    )
    .bind(id)
    .bind(title)
    .bind(r.subject.trim())
    .bind(s)
    .bind(e)
    .bind(u.id)
    .bind(r.shuffle_questions)
    .bind(r.shuffle_options)
    .bind(class)
    .execute(&st.pool)
    .await?;
    Ok((StatusCode::CREATED, Json(fetch(&st, id).await?)))
}

async fn get_one(
    _: RequireGuru,
    State(st): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<ExamDto>, AppError> {
    Ok(Json(fetch(&st, parse_id(&id)?).await?))
}

async fn update(
    _: RequireGuru,
    State(st): State<AppState>,
    Path(id): Path<String>,
    JsonBody(r): JsonBody<ExamReq>,
) -> Result<Json<ExamDto>, AppError> {
    let id = parse_id(&id)?;
    let (title, s, e, class) = validate(&r)?;
    // GB8: replace the 409 below with re-publish through publish()
    let n = sqlx::query(
        "UPDATE exams SET title=$2, subject=$3, start_at=$4, end_at=$5, shuffle_questions=$6, \
         shuffle_options=$7, class_name=$8 WHERE id=$1 AND status='DRAFT'",
    )
    .bind(id)
    .bind(title)
    .bind(r.subject.trim())
    .bind(s)
    .bind(e)
    .bind(r.shuffle_questions)
    .bind(r.shuffle_options)
    .bind(class)
    .execute(&st.pool)
    .await?
    .rows_affected();
    if n == 0 {
        fetch(&st, id).await?; // 404 if absent
        return Err(AppError::Conflict(
            "Batalkan terbit dulu sebelum mengubah ujian".into(),
        ));
    }
    Ok(Json(fetch(&st, id).await?))
}

async fn delete(
    _: RequireGuru,
    State(st): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, AppError> {
    let id = parse_id(&id)?;
    if sqlx::query("DELETE FROM exams WHERE id=$1 AND status='DRAFT'")
        .bind(id)
        .execute(&st.pool)
        .await?
        .rows_affected()
        == 1
    {
        return Ok(StatusCode::NO_CONTENT);
    }
    fetch(&st, id).await?; // 404 if absent
    Err(AppError::Conflict(
        "Ujian yang sudah dipublikasikan tidak bisa dihapus".into(),
    ))
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/guru/exams", get(list).post(create))
        .route(
            "/api/guru/exams/:id",
            get(get_one).put(update).delete(delete),
        )
}
