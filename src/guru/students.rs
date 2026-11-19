use super::auth::{hash_password, RequireAdmin};
use crate::{csv_import::parse_students, error::AppError, extract::JsonBody, AppState};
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

const MAX_CSV: usize = 1024 * 1024;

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

async fn import(
    _: RequireAdmin,
    State(st): State<AppState>,
    mut mp: Multipart,
) -> Result<Response, AppError> {
    let bad = || AppError::Unprocessable("Berkas CSV wajib diisi".into());
    // multipart read errors are body-limit hits (413) or malformed bodies
    let read_err = |e: axum::extract::multipart::MultipartError| {
        if e.status() == StatusCode::PAYLOAD_TOO_LARGE {
            AppError::Unprocessable("Berkas terlalu besar".into())
        } else {
            bad()
        }
    };
    let mut data = None;
    while let Some(field) = mp.next_field().await.map_err(read_err)? {
        if field.name() == Some("file") {
            data = Some(field.bytes().await.map_err(read_err)?);
            break;
        }
    }
    let data = data.ok_or_else(bad)?;
    if data.len() > MAX_CSV {
        return Err(AppError::Unprocessable("Berkas terlalu besar".into()));
    }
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
        .route("/api/guru/admin/students", get(list))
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
