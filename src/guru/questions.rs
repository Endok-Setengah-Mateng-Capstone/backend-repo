use super::{
    auth::RequireGuru,
    exams::parse_id,
    publish::{lock_exam, republish},
};
use crate::{
    csv_import::{parse_questions, read_file, MAX_CSV},
    error::AppError,
    AppState,
};
use axum::{
    extract::{DefaultBodyLimit, Multipart, Path, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post, put},
    Json, Router,
};
use serde::Serialize;
use serde_json::json;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OptionDto {
    id: Uuid,
    text: String,
    is_correct: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionDto {
    id: Uuid,
    no: i32,
    text: String,
    qtype: String,
    points: f64,
    options: Vec<OptionDto>,
    has_image: bool,
}

#[derive(sqlx::FromRow)]
struct QRow {
    id: Uuid,
    no: i32,
    text: String,
    qtype: String,
    points: f64,
    has_image: bool,
}

pub use crate::image_prep::sniff_image;
use crate::image_prep::{prepare, MAX_UPLOAD};

static IMAGE_SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

fn unprocessable<T>(m: &str) -> Result<T, AppError> {
    Err(AppError::Unprocessable(m.into()))
}

fn q_not_found() -> AppError {
    AppError::NotFound("Soal tidak ditemukan".into())
}

struct Form {
    text: String,
    qtype: String,
    points: f64,
    options: Vec<String>,
    correct: Vec<bool>,
    image: Option<(Vec<u8>, &'static str)>,
    remove_image: bool,
}

pub const BAD_POINTS: &str = "Bobot soal harus lebih dari 0 dan paling besar 100";

/// Parses a weight: `2.5` or `2,5`, > 0, <= 100, at most 2 decimals.
pub fn parse_points(s: &str) -> Option<f64> {
    let s = s.trim().replace(',', ".");
    let ok = !s.is_empty()
        && s.chars().all(|c| c.is_ascii_digit() || c == '.')
        && s.matches('.').count() <= 1
        && s.split('.').nth(1).map_or(0, str::len) <= 2;
    s.parse::<f64>()
        .ok()
        .filter(|p| ok && *p > 0.0 && *p <= 100.0)
}

/// Shared question rules (form + CSV). `keys` are 0-based option indexes.
/// Returns the per-option correctness flags.
pub fn validate(
    text: &str,
    qtype: &str,
    options: &[String],
    keys: &[usize],
) -> Result<Vec<bool>, &'static str> {
    if text.is_empty() {
        return Err("Teks soal wajib diisi");
    }
    if qtype != "SINGLE" && qtype != "MULTI" {
        return Err("Tipe soal harus SINGLE atau MULTI");
    }
    if !(2..=6).contains(&options.len()) || options.iter().any(String::is_empty) {
        return Err("Soal harus punya 2 sampai 6 opsi yang terisi");
    }
    let mut correct = vec![false; options.len()];
    for &i in keys {
        *correct
            .get_mut(i)
            .ok_or("Kunci jawaban merujuk opsi yang tidak ada")? = true;
    }
    let n = correct.iter().filter(|c| **c).count();
    if qtype == "SINGLE" && n != 1 {
        return Err("Soal pilihan tunggal harus punya tepat satu kunci");
    }
    if n == 0 {
        return Err("Soal pilihan ganda harus punya minimal satu kunci");
    }
    Ok(correct)
}

async fn parse_form(mut mp: Multipart) -> Result<Form, AppError> {
    let bad = || AppError::Unprocessable("Data tidak valid".into());
    let (mut text, mut qtype, mut points) = (String::new(), String::new(), None);
    let (mut options, mut idx) = (vec![], vec![]);
    let (mut image, mut remove_image) = (None, false);
    while let Some(f) = mp.next_field().await.map_err(|_| bad())? {
        let name = f.name().unwrap_or("").to_owned();
        if name == "image" {
            let b = f.bytes().await.map_err(|_| bad())?;
            if !b.is_empty() {
                if b.len() > MAX_UPLOAD {
                    return unprocessable("Gambar maksimal 5 MB");
                }
                // Decoding and resizing a phone photo is CPU- and memory-heavy: keep it off the
                // async workers and run at most two at once.
                // ponytail: fixed 2 slots for a handful of teachers; make it configurable if
                // uploads start queueing.
                let _slot = IMAGE_SLOTS
                    .acquire()
                    .await
                    .map_err(|e| AppError::Internal(format!("image slot: {e}")))?;
                let prepared = tokio::task::spawn_blocking(move || prepare(&b))
                    .await
                    .map_err(|e| AppError::Internal(format!("image task: {e}")))?;
                image = Some(prepared.map_err(|m| AppError::Unprocessable(m.into()))?);
            }
            continue;
        }
        let v = f.text().await.map_err(|_| bad())?;
        match name.as_str() {
            "text" => text = v.trim().to_owned(),
            "qtype" => qtype = v,
            "points" if !v.trim().is_empty() => {
                points = Some(
                    parse_points(&v).ok_or_else(|| AppError::Unprocessable(BAD_POINTS.into()))?,
                )
            }
            "option_text" => options.push(v.trim().to_owned()),
            "correct" => idx.push(v.trim().parse::<usize>().map_err(|_| bad())?),
            "remove_image" => remove_image = v.trim() == "1",
            _ => {}
        }
    }
    let correct =
        validate(&text, &qtype, &options, &idx).map_err(|m| AppError::Unprocessable(m.into()))?;
    Ok(Form {
        text,
        qtype,
        points: points.unwrap_or(1.0),
        options,
        correct,
        image,
        remove_image,
    })
}

async fn load(
    db: &PgPool,
    exam: Option<Uuid>,
    id: Option<Uuid>,
) -> Result<Vec<QuestionDto>, AppError> {
    let qs: Vec<QRow> = sqlx::query_as(
        "SELECT id, no, text, qtype, points::float8 AS points, image IS NOT NULL AS has_image \
         FROM questions WHERE ($1::uuid IS NULL OR exam_id=$1) AND ($2::uuid IS NULL OR id=$2) \
         ORDER BY no",
    )
    .bind(exam)
    .bind(id)
    .fetch_all(db)
    .await?;
    let ids: Vec<Uuid> = qs.iter().map(|q| q.id).collect();
    let opts: Vec<(Uuid, Uuid, String, bool)> = sqlx::query_as(
        "SELECT question_id, id, text, is_correct FROM options WHERE question_id = ANY($1) \
         ORDER BY ord",
    )
    .bind(&ids)
    .fetch_all(db)
    .await?;
    Ok(qs
        .into_iter()
        .map(|q| QuestionDto {
            options: opts
                .iter()
                .filter(|o| o.0 == q.id)
                .map(|o| OptionDto {
                    id: o.1,
                    text: o.2.clone(),
                    is_correct: o.3,
                })
                .collect(),
            id: q.id,
            no: q.no,
            text: q.text,
            qtype: q.qtype,
            points: q.points,
            has_image: q.has_image,
        })
        .collect())
}

/// Locks the exam row; 404 if absent. Returns whether it is PUBLISHED (then re-publish before commit).
async fn lock(tx: &mut PgConnection, exam: Uuid) -> Result<bool, AppError> {
    lock_exam(tx, exam)
        .await?
        .map(|s| s == "PUBLISHED")
        .ok_or_else(|| AppError::NotFound("Ujian tidak ditemukan".into()))
}

/// Re-publishes inside the edit's transaction; an invalid result rolls the edit back (422).
async fn finish(tx: &mut PgConnection, exam: Uuid, published: bool) -> Result<(), AppError> {
    if published {
        republish(tx, exam, None).await?;
    }
    Ok(())
}

async fn exam_of(db: &PgPool, id: Uuid) -> Result<Uuid, AppError> {
    sqlx::query_scalar("SELECT exam_id FROM questions WHERE id=$1")
        .bind(id)
        .fetch_optional(db)
        .await?
        .ok_or_else(q_not_found)
}

fn qid(id: &str) -> Result<Uuid, AppError> {
    id.parse().map_err(|_| q_not_found())
}

/// Upserts options by `ord`; existing rows keep their ids.
async fn put_options(tx: &mut PgConnection, q: Uuid, f: &Form) -> Result<(), AppError> {
    for (i, (t, c)) in f.options.iter().zip(&f.correct).enumerate() {
        let n = sqlx::query(
            "UPDATE options SET text=$3, is_correct=$4 WHERE question_id=$1 AND ord=$2",
        )
        .bind(q)
        .bind(i as i32)
        .bind(t)
        .bind(c)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if n == 0 {
            sqlx::query(
                "INSERT INTO options (id, question_id, ord, text, is_correct) VALUES ($1,$2,$3,$4,$5)",
            )
            .bind(Uuid::new_v4())
            .bind(q)
            .bind(i as i32)
            .bind(t)
            .bind(c)
            .execute(&mut *tx)
            .await?;
        }
    }
    Ok(())
}

fn image_args(f: &Form) -> (Option<&Vec<u8>>, Option<&'static str>) {
    f.image
        .as_ref()
        .map_or((None, None), |(b, m)| (Some(b), Some(*m)))
}

async fn list(
    _: RequireGuru,
    State(st): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Vec<QuestionDto>>, AppError> {
    let id = parse_id(&id)?;
    let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM exams WHERE id=$1)")
        .bind(id)
        .fetch_one(&st.pool)
        .await?;
    if !exists {
        return Err(AppError::NotFound("Ujian tidak ditemukan".into()));
    }
    Ok(Json(load(&st.pool, Some(id), None).await?))
}

async fn create(
    _: RequireGuru,
    State(st): State<AppState>,
    Path(id): Path<String>,
    mp: Multipart,
) -> Result<(StatusCode, Json<QuestionDto>), AppError> {
    let exam = parse_id(&id)?;
    let f = parse_form(mp).await?;
    let mut tx = st.pool.begin().await?;
    let published = lock(&mut tx, exam).await?;
    let q = insert(&mut tx, exam, &f).await?;
    finish(&mut tx, exam, published).await?;
    tx.commit().await?;
    let dto = load(&st.pool, None, Some(q))
        .await?
        .into_iter()
        .next()
        .ok_or_else(q_not_found)?;
    Ok((StatusCode::CREATED, Json(dto)))
}

/// Appends a question (next `no`) with its options inside the caller's transaction.
async fn insert(tx: &mut PgConnection, exam: Uuid, f: &Form) -> Result<Uuid, AppError> {
    let q = Uuid::new_v4();
    let (img, mime) = image_args(f);
    sqlx::query(
        "INSERT INTO questions (id, exam_id, no, text, qtype, points, image, image_mime) VALUES \
         ($1,$2,(SELECT COALESCE(MAX(no),0)+1 FROM questions WHERE exam_id=$2),$3,$4,\
         $5::float8::numeric,$6,$7)",
    )
    .bind(q)
    .bind(exam)
    .bind(&f.text)
    .bind(&f.qtype)
    .bind(f.points)
    .bind(img)
    .bind(mime)
    .execute(&mut *tx)
    .await?;
    put_options(tx, q, f).await?;
    Ok(q)
}

async fn import(
    _: RequireGuru,
    State(st): State<AppState>,
    Path(id): Path<String>,
    mp: Multipart,
) -> Result<Response, AppError> {
    let exam = parse_id(&id)?;
    let data = read_file(mp).await?;
    let rows = match parse_questions(&data) {
        Ok(r) => r,
        Err(errors) => {
            return Ok((
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(json!({ "errors": errors })),
            )
                .into_response())
        }
    };
    let mut tx = st.pool.begin().await?;
    let published = lock(&mut tx, exam).await?;
    for r in &rows {
        let f = Form {
            text: r.text.clone(),
            qtype: r.qtype.into(),
            points: r.points,
            options: r.options.clone(),
            correct: r.correct.clone(),
            image: None,
            remove_image: false,
        };
        insert(&mut tx, exam, &f).await?;
    }
    finish(&mut tx, exam, published).await?;
    tx.commit().await?;
    Ok(Json(json!({ "imported": rows.len() })).into_response())
}

async fn update(
    _: RequireGuru,
    State(st): State<AppState>,
    Path(id): Path<String>,
    mp: Multipart,
) -> Result<Json<QuestionDto>, AppError> {
    let q = qid(&id)?;
    let f = parse_form(mp).await?;
    let exam = exam_of(&st.pool, q).await?;
    let mut tx = st.pool.begin().await?;
    let published = lock(&mut tx, exam).await?;
    let (img, mime) = image_args(&f);
    let n = sqlx::query(
        "UPDATE questions SET text=$2, qtype=$3, points=$4::float8::numeric, \
         image = CASE WHEN $5::bytea IS NOT NULL THEN $5 WHEN $7 THEN NULL ELSE image END, \
         image_mime = CASE WHEN $5::bytea IS NOT NULL THEN $6 WHEN $7 THEN NULL ELSE image_mime END \
         WHERE id=$1",
    )
    .bind(q)
    .bind(&f.text)
    .bind(&f.qtype)
    .bind(f.points)
    .bind(img)
    .bind(mime)
    .bind(f.remove_image)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if n == 0 {
        return Err(q_not_found()); // deleted concurrently
    }
    // Keep option ids stable per ord: answers.selected references them after re-publish.
    sqlx::query("DELETE FROM options WHERE question_id=$1 AND ord >= $2")
        .bind(q)
        .bind(f.options.len() as i32)
        .execute(&mut *tx)
        .await?;
    put_options(&mut tx, q, &f).await?;
    finish(&mut tx, exam, published).await?;
    tx.commit().await?;
    let dto = load(&st.pool, None, Some(q))
        .await?
        .into_iter()
        .next()
        .ok_or_else(q_not_found)?;
    Ok(Json(dto))
}

async fn delete(
    _: RequireGuru,
    State(st): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, AppError> {
    let q = qid(&id)?;
    let exam = exam_of(&st.pool, q).await?;
    let mut tx = st.pool.begin().await?;
    let published = lock(&mut tx, exam).await?;
    let no: Option<i32> = sqlx::query_scalar("DELETE FROM questions WHERE id=$1 RETURNING no")
        .bind(q)
        .fetch_optional(&mut *tx)
        .await?;
    let no = no.ok_or_else(q_not_found)?;
    // Two steps: a single `no = no - 1` can hit UNIQUE(exam_id, no) mid-update.
    for sql in [
        "UPDATE questions SET no = -(no - 1) WHERE exam_id=$1 AND no > $2",
        "UPDATE questions SET no = -no WHERE exam_id=$1 AND no < 0",
    ] {
        sqlx::query(sql)
            .bind(exam)
            .bind(no)
            .execute(&mut *tx)
            .await?;
    }
    finish(&mut tx, exam, published).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn image(
    _: RequireGuru,
    State(st): State<AppState>,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let row: Option<(Vec<u8>, String)> =
        sqlx::query_as("SELECT image, image_mime FROM questions WHERE id=$1 AND image IS NOT NULL")
            .bind(qid(&id)?)
            .fetch_optional(&st.pool)
            .await?;
    let (b, m) = row.ok_or_else(|| AppError::NotFound("Gambar tidak ditemukan".into()))?;
    Ok((
        [
            (header::CONTENT_TYPE, m.as_str()),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        b,
    )
        .into_response())
}

pub fn router() -> Router<AppState> {
    Router::new()
        // 1 MB headroom over MAX_UPLOAD so the handler answers 422 "Gambar maksimal 5 MB" itself
        .route(
            "/api/guru/exams/:id/questions",
            get(list)
                .post(create)
                .layer(DefaultBodyLimit::max(MAX_UPLOAD + 1024 * 1024)),
        )
        // body cap above 1 MB so the handler can answer 422 "Berkas terlalu besar" itself
        .route(
            "/api/guru/exams/:id/questions/import",
            post(import).layer(DefaultBodyLimit::max(MAX_CSV * 4)),
        )
        .route(
            "/api/guru/questions/:id",
            put(update)
                .delete(delete)
                .layer(DefaultBodyLimit::max(MAX_UPLOAD + 1024 * 1024)),
        )
        .route("/api/guru/questions/:id/image", get(image))
}
