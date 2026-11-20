pub mod accounts;
pub mod auth;
pub mod exams;
pub mod publish;
pub mod questions;
pub mod readiness;
pub mod review;
pub mod results;
pub mod students;

use crate::{error::AppError, AppState};
use axum::{
    extract::Request,
    http::{header, Method},
    middleware::{self, Next},
    response::Response,
    Router,
};

/// Rejects non-GET requests whose Content-Type is not JSON or multipart.
async fn content_type_guard(req: Request, next: Next) -> Result<Response, AppError> {
    if req.method() != Method::GET && req.method() != Method::HEAD {
        let ct = req
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        if !(ct.starts_with("application/json") || ct.starts_with("multipart/form-data")) {
            return Err(AppError::UnsupportedMediaType(
                "Content-Type tidak didukung".into(),
            ));
        }
    }
    Ok(next.run(req).await)
}

/// All `/api/guru/*` routes; later tasks merge their routers here.
pub fn router() -> Router<AppState> {
    Router::new()
        .merge(auth::router())
        .merge(exams::router())
        .merge(review::router())
        .merge(results::router())
        .merge(accounts::router())
        .merge(students::router())
        .merge(questions::router())
        .merge(readiness::router())
        .merge(publish::router())
        .layer(middleware::from_fn(content_type_guard))
}
