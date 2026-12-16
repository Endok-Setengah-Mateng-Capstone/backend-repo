pub mod api;
pub mod config;
pub mod crypto;
pub mod csv_export;
pub mod csv_import;
pub mod error;
pub mod extract;
pub mod guru;
pub mod image_prep;
pub mod time;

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
        .merge(guru::router())
        .merge(api::router())
        .with_state(AppState { pool, cfg })
}
