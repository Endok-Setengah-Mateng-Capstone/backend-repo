use super::auth::{hash_password, RequireAdmin};
use crate::{error::AppError, extract::JsonBody, AppState};
use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::FromRow;
use uuid::Uuid;

#[derive(Serialize, FromRow)]
struct Account {
    id: Uuid,
    username: String,
    name: String,
    role: String,
    active: bool,
}

#[derive(Deserialize)]
struct NewAccount {
    username: String,
    name: String,
    password: String,
}

async fn list(_: RequireAdmin, State(st): State<AppState>) -> Result<Json<Vec<Account>>, AppError> {
    Ok(Json(
        sqlx::query_as("SELECT id, username, name, role, active FROM users ORDER BY username")
            .fetch_all(&st.pool)
            .await?,
    ))
}

async fn create(
    _: RequireAdmin,
    State(st): State<AppState>,
    JsonBody(b): JsonBody<NewAccount>,
) -> Result<(StatusCode, Json<Account>), AppError> {
    let (username, name) = (b.username.trim(), b.name.trim());
    if username.is_empty() || name.is_empty() || b.password.trim().is_empty() {
        return Err(AppError::Unprocessable(
            "Username, nama, dan password wajib diisi".into(),
        ));
    }
    let hash = hash_password(&b.password)?;
    let acc: Option<Account> = sqlx::query_as(
        "INSERT INTO users (id, username, name, role, password_hash) VALUES ($1,$2,$3,'GURU',$4) \
         ON CONFLICT (username) DO NOTHING RETURNING id, username, name, role, active",
    )
    .bind(Uuid::new_v4())
    .bind(username)
    .bind(name)
    .bind(hash)
    .fetch_optional(&st.pool)
    .await?;
    let acc = acc.ok_or_else(|| AppError::Unprocessable("Username sudah dipakai".into()))?;
    Ok((StatusCode::CREATED, Json(acc)))
}

#[derive(Deserialize)]
struct ResetReq {
    password: String,
}

fn not_found() -> AppError {
    AppError::NotFound("Akun tidak ditemukan".into())
}

async fn reset_password(
    _: RequireAdmin,
    State(st): State<AppState>,
    Path(id): Path<Uuid>,
    JsonBody(b): JsonBody<ResetReq>,
) -> Result<StatusCode, AppError> {
    if b.password.trim().is_empty() {
        return Err(AppError::Unprocessable("Password wajib diisi".into()));
    }
    let hash = hash_password(&b.password)?;
    let mut tx = st.pool.begin().await?;
    let n = sqlx::query("UPDATE users SET password_hash = $2 WHERE id = $1")
        .bind(id)
        .bind(hash)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(not_found());
    }
    // A reset usually means the old password leaked: end every open session of that account.
    sqlx::query("DELETE FROM sessions WHERE user_id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Flips `active`; deactivating also ends every open session of that account.
async fn toggle(
    RequireAdmin(me): RequireAdmin,
    State(st): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    if id == me.id {
        return Err(AppError::Unprocessable(
            "Tidak bisa menonaktifkan akun sendiri".into(),
        ));
    }
    let mut tx = st.pool.begin().await?;
    let active: bool =
        sqlx::query_scalar("UPDATE users SET active = NOT active WHERE id = $1 RETURNING active")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(not_found)?;
    if !active {
        sqlx::query("DELETE FROM sessions WHERE user_id = $1")
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(Json(json!({ "active": active })))
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/guru/admin/accounts", get(list).post(create))
        .route(
            "/api/guru/admin/accounts/:id/reset-password",
            post(reset_password),
        )
        .route("/api/guru/admin/accounts/:id/toggle", post(toggle))
}
