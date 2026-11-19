use crate::error::AppError;
use axum::{
    extract::{FromRequest, Request},
    Json,
};
use serde::de::DeserializeOwned;

/// JSON body extractor whose rejections use the `{"error":...}` contract (422).
pub struct JsonBody<T>(pub T);

#[axum::async_trait]
impl<S: Send + Sync, T: DeserializeOwned> FromRequest<S> for JsonBody<T> {
    type Rejection = AppError;
    async fn from_request(req: Request, st: &S) -> Result<Self, AppError> {
        Json::<T>::from_request(req, st)
            .await
            .map(|Json(v)| Self(v))
            .map_err(|_| AppError::Unprocessable("Data tidak valid".into()))
    }
}
