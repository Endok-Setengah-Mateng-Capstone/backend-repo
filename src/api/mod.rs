pub mod auth;
pub mod dto;

use crate::AppState;
use axum::Router;

/// Student routes (`/auth/login`, `/time`, ...). Deliberately not under `/api/guru`, so the guru content-type guard does not apply.
pub fn router() -> Router<AppState> {
    Router::new().merge(auth::router())
}
