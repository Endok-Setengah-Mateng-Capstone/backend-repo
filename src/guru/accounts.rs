use super::auth::{hash_password, RequireAdmin};
use crate::{error::AppError, extract::JsonBody, AppState};
use axum::{extract::State, http::StatusCode, routing::get, Json, Router};
use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use uuid::Uuid;

#[derive(Serialize, FromRow)]
struct Account {
    id: Uuid,
    username: String,
    name: String,
    role: String,
}

#[derive(Deserialize)]
struct NewAccount {
    username: String,
    name: String,
    password: String,
}

async fn list(_: RequireAdmin, State(st): State<AppState>) -> Result<Json<Vec<Account>>, AppError> {
    Ok(Json(
        sqlx::query_as("SELECT id, username, name, role FROM users ORDER BY username")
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
         ON CONFLICT (username) DO NOTHING RETURNING id, username, name, role",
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

pub fn router() -> Router<AppState> {
    Router::new().route("/api/guru/admin/accounts", get(list).post(create))
}
