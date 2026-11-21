#![allow(dead_code)]
use axum::{
    body::Body,
    http::{header, Method, Request, StatusCode},
    Router,
};
use backend::{build_app, Config};
use http_body_util::BodyExt;
use serde_json::Value;
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

pub async fn app(pool: PgPool) -> Router {
    build_app(
        pool,
        Config {
            cookie_secure: false,
            database_url: String::new(),
        },
    )
}

/// Inserts a user plus a live session row directly and returns the cookie `session=<id>`.
/// `role` is "ADMIN" or "GURU". Same table and cookie name as the real login (GB2).
pub async fn login_as(_app: &Router, pool: &PgPool, role: &str) -> String {
    let uid = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, username, name, role, password_hash) VALUES ($1,$2,$3,$4,'x')",
    )
    .bind(uid)
    .bind(format!("u-{uid}"))
    .bind(format!("Test {role}"))
    .bind(role)
    .execute(pool)
    .await
    .unwrap();
    let sid = format!("test-{}", Uuid::new_v4().simple());
    sqlx::query("INSERT INTO sessions (id, user_id, expires_at) VALUES ($1,$2, now() + interval '12 hours')")
        .bind(backend::guru::auth::session_key(&sid))
        .bind(uid)
        .execute(pool)
        .await
        .unwrap();
    format!("session={sid}")
}

async fn finish(app: &Router, req: Request<Body>) -> (StatusCode, Value) {
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    let v = serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()));
    (status, v)
}

fn base(method: Method, path: &str, cookie: &str) -> axum::http::request::Builder {
    let b = Request::builder().method(method).uri(path);
    if cookie.is_empty() {
        b
    } else {
        b.header(header::COOKIE, cookie)
    }
}

pub async fn get_json(app: &Router, path: &str, cookie: &str) -> (StatusCode, Value) {
    finish(
        app,
        base(Method::GET, path, cookie).body(Body::empty()).unwrap(),
    )
    .await
}

pub async fn send_json(
    app: &Router,
    method: Method,
    path: &str,
    cookie: &str,
    body: Value,
) -> (StatusCode, Value) {
    let req = base(method, path, cookie)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    finish(app, req).await
}

/// parts: (field name, filename or "" for a plain text field, bytes)
pub async fn send_multipart(
    app: &Router,
    path: &str,
    cookie: &str,
    parts: &[(&str, &str, &[u8])],
) -> (StatusCode, Value) {
    send_multipart_as(app, Method::POST, path, cookie, parts).await
}

pub async fn send_multipart_as(
    app: &Router,
    method: Method,
    path: &str,
    cookie: &str,
    parts: &[(&str, &str, &[u8])],
) -> (StatusCode, Value) {
    let boundary = "XBOUNDARYX";
    let mut body: Vec<u8> = Vec::new();
    for (name, filename, data) in parts {
        body.extend_from_slice(
            format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"").as_bytes(),
        );
        if !filename.is_empty() {
            body.extend_from_slice(
                format!("; filename=\"{filename}\"\r\nContent-Type: application/octet-stream")
                    .as_bytes(),
            );
        }
        body.extend_from_slice(b"\r\n\r\n");
        body.extend_from_slice(data);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    let req = base(method, path, cookie)
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(Body::from(body))
        .unwrap();
    finish(app, req).await
}

/// Student API request (Bearer auth, optional JSON body) from device `dev-1`.
pub async fn api_json(
    app: &Router,
    method: Method,
    path: &str,
    token: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    api_dev(app, method, path, token, Some("dev-1"), body).await
}

/// Like `api_json` with an explicit `X-Device-Id` (`None` omits the header).
pub async fn api_dev(
    app: &Router,
    method: Method,
    path: &str,
    token: &str,
    device: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut b = Request::builder().method(method).uri(path);
    if !token.is_empty() {
        b = b.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    if let Some(d) = device {
        b = b.header("x-device-id", d);
    }
    let req = match body {
        Some(v) => b
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(v.to_string())),
        None => b.body(Body::empty()),
    }
    .unwrap();
    finish(app, req).await
}
