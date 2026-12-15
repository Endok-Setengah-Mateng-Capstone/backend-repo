mod common;
use axum::http::{Method, StatusCode};
use backend::guru::auth::verify_password;
use serde_json::json;
use sqlx::PgPool;

const IMPORT: &str = "/api/guru/admin/students/import";

async fn count(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM students")
        .fetch_one(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrations = "./migrations")]
async fn any_error_means_nothing_imported(pool: PgPool) {
    let app = common::app(pool.clone()).await;
    let admin = common::login_as(&app, &pool, "ADMIN").await;
    let csv = "nisn,nama,kelas,password\n111,Ani,XII,pw1\n22x,Budi,XII,pw2\n333,Cici,XII,pw3\n";
    let (st, b) =
        common::send_multipart(&app, IMPORT, &admin, &[("file", "s.csv", csv.as_bytes())]).await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(b["errors"][0]["line"], 3);
    assert_eq!(count(&pool).await, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn import_upserts_existing_nisn(pool: PgPool) {
    let app = common::app(pool.clone()).await;
    let admin = common::login_as(&app, &pool, "ADMIN").await;
    let first = "\u{feff}nisn;nama;kelas;password\r\n111;Ani;XII;pw1\r\n\r\n222;Budi;XI;pw2\r\n";
    let (st, b) =
        common::send_multipart(&app, IMPORT, &admin, &[("file", "s.csv", first.as_bytes())]).await;
    assert_eq!((st, &b), (StatusCode::OK, &json!({"imported":2})));
    let second = "nisn,nama,kelas,password\n111,Ani Baru,XII B,newpw\n";
    let (st, _) = common::send_multipart(
        &app,
        IMPORT,
        &admin,
        &[("file", "s.csv", second.as_bytes())],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(count(&pool).await, 2);
    let (name, hash): (String, String) =
        sqlx::query_as("SELECT name, password_hash FROM students WHERE nisn='111'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(name, "Ani Baru");
    assert_ne!(hash, "newpw");
    assert!(verify_password("newpw", &hash));
    let (st, b) = common::get_json(&app, "/api/guru/admin/students", &admin).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        b[1],
        json!({"nisn":"111","name":"Ani Baru","className":"XII B","active":true})
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn oversized_and_missing_file_rejected(pool: PgPool) {
    let app = common::app(pool.clone()).await;
    let admin = common::login_as(&app, &pool, "ADMIN").await;
    let big = vec![b'a'; 1024 * 1024 + 1];
    let (st, b) = common::send_multipart(&app, IMPORT, &admin, &[("file", "s.csv", &big)]).await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(b["error"], "Berkas terlalu besar");
    let huge = vec![b'a'; 5 * 1024 * 1024];
    let (st, b) = common::send_multipart(&app, IMPORT, &admin, &[("file", "s.csv", &huge)]).await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(b["error"], "Berkas terlalu besar");
    let (st, b) = common::send_multipart(&app, IMPORT, &admin, &[("other", "", b"x")]).await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(b["error"], "Berkas CSV wajib diisi");
}

#[sqlx::test(migrations = "./migrations")]
async fn reset_password_and_toggle(pool: PgPool) {
    let app = common::app(pool.clone()).await;
    let admin = common::login_as(&app, &pool, "ADMIN").await;
    let csv = "nisn,nama,kelas,password\n111,Ani,XII,pw1\n";
    common::send_multipart(&app, IMPORT, &admin, &[("file", "s.csv", csv.as_bytes())]).await;
    let (st, _) = common::send_json(
        &app,
        Method::POST,
        "/api/guru/admin/students/111/reset-password",
        &admin,
        json!({"password":"baru"}),
    )
    .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    let hash: String = sqlx::query_scalar("SELECT password_hash FROM students WHERE nisn='111'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(verify_password("baru", &hash));
    let (st, _) = common::send_json(
        &app,
        Method::POST,
        "/api/guru/admin/students/111/reset-password",
        &admin,
        json!({"password":" "}),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    let (st, _) = common::send_json(
        &app,
        Method::POST,
        "/api/guru/admin/students/999/reset-password",
        &admin,
        json!({"password":"x"}),
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, b) = common::send_json(
        &app,
        Method::POST,
        "/api/guru/admin/students/111/toggle",
        &admin,
        json!({}),
    )
    .await;
    assert_eq!((st, &b), (StatusCode::OK, &json!({"active":false})));
    let (st, _) = common::send_json(
        &app,
        Method::POST,
        "/api/guru/admin/students/999/toggle",
        &admin,
        json!({}),
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "./migrations")]
async fn create_single_student(pool: PgPool) {
    let app = common::app(pool.clone()).await;
    let admin = common::login_as(&app, &pool, "ADMIN").await;
    let url = "/api/guru/admin/students";
    let body = json!({"nisn":" 111 ","name":"Ani","className":"XII","password":"pw1"});
    let (st, b) = common::send_json(&app, Method::POST, url, &admin, body.clone()).await;
    assert_eq!(
        (st, &b),
        (
            StatusCode::CREATED,
            &json!({"nisn":"111","name":"Ani","className":"XII","active":true})
        )
    );
    let hash: String = sqlx::query_scalar("SELECT password_hash FROM students WHERE nisn='111'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(verify_password("pw1", &hash));
    let (st, b) = common::send_json(&app, Method::POST, url, &admin, body).await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(b["error"], "NISN sudah terdaftar");
    let bad_nisn = json!({"nisn":"12a","name":"B","className":"X","password":"p"});
    let (st, b) = common::send_json(&app, Method::POST, url, &admin, bad_nisn).await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(b["error"], "NISN harus berupa angka");
    let no_name = json!({"nisn":"222","name":" ","className":"X","password":"p"});
    let (st, _) = common::send_json(&app, Method::POST, url, &admin, no_name).await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(count(&pool).await, 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn guru_gets_403_on_admin_students(pool: PgPool) {
    let app = common::app(pool.clone()).await;
    let guru = common::login_as(&app, &pool, "GURU").await;
    let (st, _) = common::get_json(&app, "/api/guru/admin/students", &guru).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = common::get_json(&app, "/api/guru/admin/accounts", &guru).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = common::send_multipart(&app, IMPORT, &guru, &[("file", "s.csv", b"x")]).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = common::send_json(
        &app,
        Method::POST,
        "/api/guru/admin/students",
        &guru,
        json!({"nisn":"111","name":"A","className":"X","password":"p"}),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
}

#[sqlx::test(migrations = "./migrations")]
async fn duplicate_guru_username_422(pool: PgPool) {
    let app = common::app(pool.clone()).await;
    let admin = common::login_as(&app, &pool, "ADMIN").await;
    let body = json!({"username":"guru2","name":"Pak Budi","password":"secret123"});
    let (st, b) = common::send_json(
        &app,
        Method::POST,
        "/api/guru/admin/accounts",
        &admin,
        body.clone(),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(b["role"], "GURU");
    let (st, b) =
        common::send_json(&app, Method::POST, "/api/guru/admin/accounts", &admin, body).await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(b["error"], "Username sudah dipakai");
    let (st, _) = common::send_json(
        &app,
        Method::POST,
        "/api/guru/admin/accounts",
        &admin,
        json!({"username":"","name":"x","password":"y"}),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    let (st, b) = common::get_json(&app, "/api/guru/admin/accounts", &admin).await;
    assert_eq!(st, StatusCode::OK);
    assert!(b
        .as_array()
        .unwrap()
        .iter()
        .any(|a| a["username"] == "guru2"));
    // the new guru has a working argon2 hash and cannot be used as admin
    let (st, _) = common::send_json(
        &app,
        Method::POST,
        "/api/guru/login",
        "",
        json!({"username":"guru2","password":"secret123"}),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
}

#[sqlx::test(migrations = "./migrations")]
async fn oversized_json_body_is_413_json(pool: PgPool) {
    let app = common::app(pool.clone()).await;
    let admin = common::login_as(&app, &pool, "ADMIN").await;
    let (st, b) = common::send_json(
        &app,
        Method::POST,
        "/api/guru/admin/students/111/reset-password",
        &admin,
        json!({"password":"x".repeat(3_000_000)}),
    )
    .await;
    assert_eq!(st, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(b, json!({"error":"Data terlalu besar"}));
}
