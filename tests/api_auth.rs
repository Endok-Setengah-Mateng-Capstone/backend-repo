mod common;
use axum::http::{Method, StatusCode};
use backend::guru::auth::{hash_password, session_key};
use common::{api_json, app};
use serde_json::{json, Value};
use sqlx::PgPool;

async fn student(pool: &PgPool, active: bool) {
    sqlx::query("INSERT INTO students (nisn, name, class_name, password_hash, active) VALUES ('111','Budi','XII-A',$1,$2)")
        .bind(hash_password("rahasia").unwrap())
        .bind(active)
        .execute(pool)
        .await
        .unwrap();
}

async fn login(app: &axum::Router, pw: &str) -> (StatusCode, Value) {
    api_json(
        app,
        Method::POST,
        "/auth/login",
        "",
        Some(json!({"nisn":"111","password":pw})),
    )
    .await
}

#[sqlx::test]
async fn login_returns_token_and_stores_only_hash(pool: PgPool) {
    student(&pool, true).await;
    let app = app(pool.clone()).await;
    let (s, v) = login(&app, "rahasia").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        (v["nisn"].as_str(), v["name"].as_str()),
        (Some("111"), Some("Budi"))
    );
    let tok = v["sessionToken"].as_str().unwrap();
    assert_eq!(tok.len(), 43);
    let hashes: Vec<String> = sqlx::query_scalar("SELECT token_hash FROM student_sessions")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(hashes, vec![session_key(tok)]);
    assert_ne!(hashes[0], tok);
}

#[sqlx::test]
async fn wrong_password_401(pool: PgPool) {
    student(&pool, true).await;
    let app = app(pool).await;
    assert_eq!(login(&app, "salah").await.0, StatusCode::UNAUTHORIZED);
    let (s, v) = api_json(
        &app,
        Method::POST,
        "/auth/login",
        "",
        Some(json!({"nisn":"nope","password":"x"})),
    )
    .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    assert!(v["error"].is_string());
}

#[sqlx::test]
async fn five_failures_lock_even_correct_password_429(pool: PgPool) {
    student(&pool, true).await;
    let app = app(pool).await;
    for _ in 0..5 {
        assert_eq!(login(&app, "salah").await.0, StatusCode::UNAUTHORIZED);
    }
    assert_eq!(
        login(&app, "rahasia").await.0,
        StatusCode::TOO_MANY_REQUESTS
    );
}

#[sqlx::test]
async fn lock_expires_after_window(pool: PgPool) {
    student(&pool, true).await;
    for _ in 0..5 {
        sqlx::query("INSERT INTO login_attempts (nisn, at, ok) VALUES ('111', now() - interval '11 minutes', false)")
            .execute(&pool)
            .await
            .unwrap();
    }
    let app = app(pool).await;
    assert_eq!(login(&app, "rahasia").await.0, StatusCode::OK);
}

#[sqlx::test]
async fn inactive_student_403(pool: PgPool) {
    student(&pool, true).await;
    let app = app(pool.clone()).await;
    let (_, v) = login(&app, "rahasia").await;
    let tok = v["sessionToken"].as_str().unwrap();
    sqlx::query("UPDATE students SET active = false")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        api_json(&app, Method::GET, "/time", tok, None).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(login(&app, "rahasia").await.0, StatusCode::FORBIDDEN);
}

#[sqlx::test]
async fn expired_session_401(pool: PgPool) {
    student(&pool, true).await;
    let app = app(pool.clone()).await;
    let (_, v) = login(&app, "rahasia").await;
    let tok = v["sessionToken"].as_str().unwrap();
    sqlx::query("UPDATE student_sessions SET expires_at = now() - interval '1 second'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        api_json(&app, Method::GET, "/time", tok, None).await.0,
        StatusCode::UNAUTHORIZED
    );
}

#[sqlx::test]
async fn time_requires_session(pool: PgPool) {
    student(&pool, true).await;
    let app = app(pool).await;
    assert_eq!(
        api_json(&app, Method::GET, "/time", "", None).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        api_json(&app, Method::GET, "/time", "bogus", None).await.0,
        StatusCode::UNAUTHORIZED
    );
    let (_, v) = login(&app, "rahasia").await;
    let (s, t) = api_json(
        &app,
        Method::GET,
        "/time",
        v["sessionToken"].as_str().unwrap(),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert!(t["serverNowMs"].as_i64().unwrap() > 1_700_000_000_000);
}
