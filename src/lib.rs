pub mod config;
pub mod error;

use axum::{routing::get, Router};
pub use config::Config;
use sqlx::PgPool;

#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub cfg: Config,
}

pub fn build_app(pool: PgPool, cfg: Config) -> Router {
    Router::new()
        .route("/health", get(|| async { "ok" }))
        .with_state(AppState { pool, cfg })
}
