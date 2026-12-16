mod common;
use axum::http::{Method, StatusCode};
use backend::guru::auth::verify_password;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

const ACCOUNTS: &str = "/api/guru/admin/accounts";

async fn create_guru(app: &axum::Router, admin: &str) -> String {
    let (st, b) = common::send_json(
        app,
        Method::POST,
        ACCOUNTS,
        admin,
        json!({"username":"siti","name":"Bu Siti","password":"lama123"}),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(b["active"], true);
    b["id"].as_str().unwrap().to_owned()
}

async fn login(app: &axum::Router, password: &str) -> (StatusCode, Value) {
    common::send_json(
        app,
        Method::POST,
        "/api/guru/login",
        "",
        json!({"username":"siti","password":password}),
    )
    .await
}

async fn toggle(app: &axum::Router, id: &str, cookie: &str) -> (StatusCode, Value) {
    common::send_json(
        app,
        Method::POST,
        &format!("{ACCOUNTS}/{id}/toggle"),
        cookie,
        json!({}),
    )
    .await
}

#[sqlx::test(migrations = "./migrations")]
async fn list_includes_active(pool: PgPool) {
    let app = common::app(pool.clone()).await;
    let admin = common::login_as(&app, &pool, "ADMIN").await;
    create_guru(&app, &admin).await;
    let (st, b) = common::get_json(&app, ACCOUNTS, &admin).await;
    assert_eq!(st, StatusCode::OK);
    let rows = b.as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|r| r["active"] == true));
}

#[sqlx::test(migrations = "./migrations")]
async fn reset_password_changes_hash(pool: PgPool) {
    let app = common::app(pool.clone()).await;
    let admin = common::login_as(&app, &pool, "ADMIN").await;
    let id = create_guru(&app, &admin).await;
    let path = format!("{ACCOUNTS}/{id}/reset-password");
    let (st, _) = common::send_json(
        &app,
        Method::POST,
        &path,
        &admin,
        json!({"password":"baru123"}),
    )
    .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    let hash: String = sqlx::query_scalar("SELECT password_hash FROM users WHERE username='siti'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(verify_password("baru123", &hash));
    let (st, b) =
        common::send_json(&app, Method::POST, &path, &admin, json!({"password":"  "})).await;
    assert_eq!(
        (st, &b["error"]),
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            &json!("Password wajib diisi")
        )
    );
    let missing = format!("{ACCOUNTS}/{}/reset-password", Uuid::new_v4());
    let (st, b) = common::send_json(
        &app,
        Method::POST,
        &missing,
        &admin,
        json!({"password":"x"}),
    )
    .await;
    assert_eq!(
        (st, &b["error"]),
        (StatusCode::NOT_FOUND, &json!("Akun tidak ditemukan"))
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn toggle_blocks_login(pool: PgPool) {
    let app = common::app(pool.clone()).await;
    let admin = common::login_as(&app, &pool, "ADMIN").await;
    let id = create_guru(&app, &admin).await;
    assert_eq!(
        toggle(&app, &id, &admin).await,
        (StatusCode::OK, json!({"active":false}))
    );
    let (st, b) = login(&app, "lama123").await;
    assert_eq!(
        (st, &b["error"]),
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            &json!("Akun dinonaktifkan, hubungi admin")
        )
    );
    // a wrong password on an inactive account still gets the generic message
    let (_, b) = login(&app, "salah").await;
    assert_eq!(b["error"], "Username atau password salah");
    assert_eq!(
        toggle(&app, &id, &admin).await,
        (StatusCode::OK, json!({"active":true}))
    );
    assert_eq!(login(&app, "lama123").await.0, StatusCode::OK);
    let (st, _) = toggle(&app, &Uuid::new_v4().to_string(), &admin).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "./migrations")]
async fn deactivate_kills_existing_session(pool: PgPool) {
    let app = common::app(pool.clone()).await;
    let admin = common::login_as(&app, &pool, "ADMIN").await;
    let guru = common::login_as(&app, &pool, "GURU").await;
    let (_, me) = common::get_json(&app, "/api/guru/me", &guru).await;
    let id = me["id"].as_str().unwrap().to_owned();
    assert_eq!(toggle(&app, &id, &admin).await.0, StatusCode::OK);
    let (st, _) = common::get_json(&app, "/api/guru/me", &guru).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM sessions WHERE user_id = $1")
        .bind(Uuid::parse_str(&id).unwrap())
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn admin_cannot_deactivate_self(pool: PgPool) {
    let app = common::app(pool.clone()).await;
    let admin = common::login_as(&app, &pool, "ADMIN").await;
    let (_, me) = common::get_json(&app, "/api/guru/me", &admin).await;
    let id = me["id"].as_str().unwrap();
    let (st, b) = toggle(&app, id, &admin).await;
    assert_eq!(
        (st, &b["error"]),
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            &json!("Tidak bisa menonaktifkan akun sendiri")
        )
    );
    assert_eq!(
        common::get_json(&app, "/api/guru/me", &admin).await.0,
        StatusCode::OK
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn guru_role_forbidden(pool: PgPool) {
    let app = common::app(pool.clone()).await;
    let admin = common::login_as(&app, &pool, "ADMIN").await;
    let guru = common::login_as(&app, &pool, "GURU").await;
    let id = create_guru(&app, &admin).await;
    assert_eq!(toggle(&app, &id, &guru).await.0, StatusCode::FORBIDDEN);
    let path = format!("{ACCOUNTS}/{id}/reset-password");
    let (st, _) =
        common::send_json(&app, Method::POST, &path, &guru, json!({"password":"x"})).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
}

#[sqlx::test(migrations = "./migrations")]
async fn reset_password_kills_sessions(pool: PgPool) {
    let app = common::app(pool.clone()).await;
    let admin = common::login_as(&app, &pool, "ADMIN").await;
    let guru = common::login_as(&app, &pool, "GURU").await;
    let (_, me) = common::get_json(&app, "/api/guru/me", &guru).await;
    let path = format!("{ACCOUNTS}/{}/reset-password", me["id"].as_str().unwrap());
    let (st, _) = common::send_json(
        &app,
        Method::POST,
        &path,
        &admin,
        json!({"password":"baru123"}),
    )
    .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    assert_eq!(
        common::get_json(&app, "/api/guru/me", &guru).await.0,
        StatusCode::UNAUTHORIZED
    );
    // the admin's own session is untouched
    assert_eq!(
        common::get_json(&app, "/api/guru/me", &admin).await.0,
        StatusCode::OK
    );
}
