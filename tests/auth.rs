mod common;
use axum::{
    body::Body,
    http::{header, Method, Request, StatusCode},
};
use backend::guru::auth::{hash_password, session_key};
use http_body_util::BodyExt;
use serde_json::json;
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

async fn seed(pool: &PgPool, role: &str) {
    sqlx::query(
        "INSERT INTO users (id, username, name, role, password_hash) VALUES ($1,'bu',$2,$3,$4)",
    )
    .bind(Uuid::new_v4())
    .bind("Bu Siti")
    .bind(role)
    .bind(hash_password("rahasia").unwrap())
    .execute(pool)
    .await
    .unwrap();
}

async fn login_req(app: &axum::Router, pw: &str) -> axum::http::Response<Body> {
    let req = Request::builder()
        .method("POST")
        .uri("/api/guru/login")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({"username":"bu","password":pw}).to_string(),
        ))
        .unwrap();
    app.clone().oneshot(req).await.unwrap()
}

#[sqlx::test(migrations = "./migrations")]
async fn wrong_password_returns_422(pool: PgPool) {
    seed(&pool, "GURU").await;
    let app = common::app(pool).await;
    let res = login_req(&app, "salah").await;
    assert_eq!(res.status(), StatusCode::UNPROCESSABLE_ENTITY);
    // unknown user gives the identical response
    let (st, b) = common::send_json(
        &app,
        Method::POST,
        "/api/guru/login",
        "",
        json!({"username":"nobody","password":"x"}),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(b["error"], "Username atau password salah");
}

#[sqlx::test(migrations = "./migrations")]
async fn right_password_sets_http_only_strict_cookie(pool: PgPool) {
    seed(&pool, "GURU").await;
    let app = common::app(pool.clone()).await;
    let res = login_req(&app, "rahasia").await;
    assert_eq!(res.status(), StatusCode::OK);
    let c = res.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .to_owned();
    assert!(c.starts_with("session="));
    assert!(c.contains("HttpOnly") && c.contains("SameSite=Strict") && c.contains("Path=/"));
    let sid = c
        .split(';')
        .next()
        .unwrap()
        .strip_prefix("session=")
        .unwrap();
    // only the hash is stored
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM sessions WHERE id=$1")
        .bind(session_key(sid))
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 1);
    let (st, b) = common::get_json(&app, "/api/guru/me", &format!("session={sid}")).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(b["name"], "Bu Siti");
    assert_eq!(b["role"], "GURU");
}

#[sqlx::test(migrations = "./migrations")]
async fn me_without_cookie_is_401(pool: PgPool) {
    let app = common::app(pool).await;
    let (st, _) = common::get_json(&app, "/api/guru/me", "").await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrations = "./migrations")]
async fn guru_cannot_open_admin_route_403(pool: PgPool) {
    use axum::{routing::get, Router};
    use backend::{guru::auth::RequireAdmin, AppState, Config};
    async fn admin_only(_: RequireAdmin) -> &'static str {
        "ok"
    }
    let app = Router::new()
        .route("/x", get(admin_only))
        .with_state(AppState {
            pool: pool.clone(),
            cfg: Config {
                cookie_secure: false,
                database_url: String::new(),
            },
        });
    let guru = common::login_as(&app, &pool, "GURU").await;
    let admin = common::login_as(&app, &pool, "ADMIN").await;
    let (st, _) = common::get_json(&app, "/x", &guru).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = common::get_json(&app, "/x", &admin).await;
    assert_eq!(st, StatusCode::OK);
}

#[sqlx::test(migrations = "./migrations")]
async fn logout_invalidates_session(pool: PgPool) {
    let app = common::app(pool.clone()).await;
    let c = common::login_as(&app, &pool, "GURU").await;
    let (st, _) = common::send_json(&app, Method::POST, "/api/guru/logout", &c, json!({})).await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    let (st, _) = common::get_json(&app, "/api/guru/me", &c).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrations = "./migrations")]
async fn expired_session_rejected_401(pool: PgPool) {
    let app = common::app(pool.clone()).await;
    let c = common::login_as(&app, &pool, "GURU").await;
    sqlx::query("UPDATE sessions SET expires_at = now() - interval '1 second'")
        .execute(&pool)
        .await
        .unwrap();
    let (st, _) = common::get_json(&app, "/api/guru/me", &c).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrations = "./migrations")]
async fn form_encoded_post_rejected_415(pool: PgPool) {
    let app = common::app(pool).await;
    for ct in [Some("application/x-www-form-urlencoded"), None] {
        let mut b = Request::builder().method("POST").uri("/api/guru/logout");
        if let Some(ct) = ct {
            b = b.header(header::CONTENT_TYPE, ct);
        }
        let res = app
            .clone()
            .oneshot(b.body(Body::from("a=b")).unwrap())
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(v, json!({"error":"Content-Type tidak didukung"}));
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn malformed_login_body_is_422_json(pool: PgPool) {
    let app = common::app(pool).await;
    for body in ["{not json", r#"{"username":"a"}"#] {
        let req = Request::builder()
            .method("POST")
            .uri("/api/guru/login")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body))
            .unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(v["error"], "Data tidak valid");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn secure_flag_and_logout_clears_cookie(pool: PgPool) {
    seed(&pool, "GURU").await;
    let app = backend::build_app(
        pool.clone(),
        backend::Config {
            cookie_secure: true,
            database_url: String::new(),
        },
    );
    let res = login_req(&app, "rahasia").await;
    let c = res.headers()[header::SET_COOKIE].to_str().unwrap();
    assert!(c.contains("; Secure"));
    let req = Request::builder()
        .method("POST")
        .uri("/api/guru/logout")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from("{}"))
        .unwrap();
    let res = app.oneshot(req).await.unwrap();
    assert!(res.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .contains("Max-Age=0"));
}
