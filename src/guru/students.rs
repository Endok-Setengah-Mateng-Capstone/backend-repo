use super::auth::{hash_password, RequireAdmin};
use crate::{
    csv_import::{parse_students, read_file, MAX_CSV},
    error::AppError,
    extract::JsonBody,
    AppState,
};
use axum::{
    extract::{DefaultBodyLimit, Multipart, Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::FromRow;

#[derive(Serialize, FromRow)]
#[serde(rename_all = "camelCase")]
struct Student {
    nisn: String,
    name: String,
    class_name: String,
    active: bool,
}

#[derive(Deserialize)]
struct ResetReq {
    password: String,
}

async fn list(_: RequireAdmin, State(st): State<AppState>) -> Result<Json<Vec<Student>>, AppError> {
    Ok(Json(
        sqlx::query_as(
            "SELECT nisn, name, class_name, active FROM students ORDER BY class_name, name, nisn",
        )
        .fetch_all(&st.pool)
        .await?,
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NewStudent {
    nisn: String,
    name: String,
    class_name: String,
    password: String,
}

async fn create(
    _: RequireAdmin,
    State(st): State<AppState>,
    JsonBody(b): JsonBody<NewStudent>,
) -> Result<(StatusCode, Json<Student>), AppError> {
    let (nisn, name, class_name) = (b.nisn.trim(), b.name.trim(), b.class_name.trim());
    // same rules as the CSV import (csv_import::parse_students)
    if nisn.is_empty() || !nisn.bytes().all(|c| c.is_ascii_digit()) {
        return Err(AppError::Unprocessable("NISN harus berupa angka".into()));
    }
    if name.is_empty() || class_name.is_empty() || b.password.trim().is_empty() {
        return Err(AppError::Unprocessable(
            "Nama, kelas, dan password wajib diisi".into(),
        ));
    }
    let hash = hash_password(&b.password)?;
    let s: Option<Student> = sqlx::query_as(
        "INSERT INTO students (nisn, name, class_name, password_hash) VALUES ($1,$2,$3,$4) \
         ON CONFLICT (nisn) DO NOTHING RETURNING nisn, name, class_name, active",
    )
    .bind(nisn)
    .bind(name)
    .bind(class_name)
    .bind(hash)
    .fetch_optional(&st.pool)
    .await?;
    let s = s.ok_or_else(|| AppError::Unprocessable("NISN sudah terdaftar".into()))?;
    Ok((StatusCode::CREATED, Json(s)))
}

async fn import(
    _: RequireAdmin,
    State(st): State<AppState>,
    mp: Multipart,
) -> Result<Response, AppError> {
    let data = read_file(mp).await?;
    let rows = match parse_students(&data) {
        Ok(r) => r,
        Err(errors) => {
            return Ok((
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(json!({ "errors": errors })),
            )
                .into_response())
        }
    };
    // argon2 is CPU-heavy: hash off the async runtime.
    let hashed = tokio::task::spawn_blocking(move || {
        rows.into_iter()
            .map(|r| hash_password(&r.password).map(|h| (r, h)))
            .collect::<Result<Vec<_>, _>>()
    })
    .await
    .map_err(|e| AppError::Internal(e.to_string()))??;
    let mut tx = st.pool.begin().await?;
    for (r, hash) in &hashed {
        sqlx::query(
            "INSERT INTO students (nisn, name, class_name, password_hash) VALUES ($1,$2,$3,$4) \
             ON CONFLICT (nisn) DO UPDATE SET name = $2, class_name = $3, password_hash = $4",
        )
        .bind(&r.nisn)
        .bind(&r.name)
        .bind(&r.class_name)
        .bind(hash)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(Json(json!({ "imported": hashed.len() })).into_response())
}

async fn reset_password(
    _: RequireAdmin,
    State(st): State<AppState>,
    Path(nisn): Path<String>,
    JsonBody(b): JsonBody<ResetReq>,
) -> Result<StatusCode, AppError> {
    if b.password.trim().is_empty() {
        return Err(AppError::Unprocessable("Password wajib diisi".into()));
    }
    let n = sqlx::query("UPDATE students SET password_hash = $2 WHERE nisn = $1")
        .bind(&nisn)
        .bind(hash_password(&b.password)?)
        .execute(&st.pool)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(AppError::NotFound("Siswa tidak ditemukan".into()));
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn toggle(
    _: RequireAdmin,
    State(st): State<AppState>,
    Path(nisn): Path<String>,
) -> Result<Json<Value>, AppError> {
    let active: Option<bool> = sqlx::query_scalar(
        "UPDATE students SET active = NOT active WHERE nisn = $1 RETURNING active",
    )
    .bind(nisn)
    .fetch_optional(&st.pool)
    .await?;
    let active = active.ok_or_else(|| AppError::NotFound("Siswa tidak ditemukan".into()))?;
    Ok(Json(json!({ "active": active })))
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/guru/admin/students", get(list).post(create))
        // body cap above 1 MB so the handler can answer 422 "Berkas terlalu besar" itself
        .route(
            "/api/guru/admin/students/import",
            post(import).layer(DefaultBodyLimit::max(MAX_CSV * 4)),
        )
        .route(
            "/api/guru/admin/students/:nisn/reset-password",
            post(reset_password),
        )
        .route("/api/guru/admin/students/:nisn/toggle", post(toggle))
}
