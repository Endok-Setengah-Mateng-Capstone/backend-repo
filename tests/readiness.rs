mod common;
use axum::http::{Method, StatusCode};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

async fn student(pool: &PgPool, nisn: &str, name: &str, class: &str, active: bool) {
    sqlx::query(
        "INSERT INTO students (nisn,name,class_name,password_hash,active) VALUES ($1,$2,$3,'x',$4)",
    )
    .bind(nisn)
    .bind(name)
    .bind(class)
    .bind(active)
    .execute(pool)
    .await
    .unwrap();
}

async fn exam(pool: &PgPool, class: Option<&str>, version: i32) -> Uuid {
    let uid: Uuid = sqlx::query_scalar("SELECT id FROM users LIMIT 1")
        .fetch_one(pool)
        .await
        .unwrap();
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO exams (id,title,start_at,end_at,created_by,class_name,version) \
         VALUES ($1,'U',now(),now()+interval '1 hour',$2,$3,$4)",
    )
    .bind(id)
    .bind(uid)
    .bind(class)
    .bind(version)
    .execute(pool)
    .await
    .unwrap();
    id
}

async fn ready(pool: &PgPool, e: Uuid, nisn: &str, v: i32) {
    sqlx::query(
        "INSERT INTO exam_readiness (exam_id,nisn,version,device_id) VALUES ($1,$2,$3,'d')",
    )
    .bind(e)
    .bind(nisn)
    .bind(v)
    .execute(pool)
    .await
    .unwrap();
}

async fn get(pool: &PgPool, e: Uuid) -> Value {
    let app = common::app(pool.clone()).await;
    let c = common::login_as(&app, pool, "GURU").await;
    let (st, b) = common::get_json(&app, &format!("/api/guru/exams/{e}/readiness"), &c).await;
    assert_eq!(st, StatusCode::OK);
    b
}

#[sqlx::test(migrations = "./migrations")]
async fn roster_respects_class_filter(pool: PgPool) {
    let app = common::app(pool.clone()).await;
    common::login_as(&app, &pool, "GURU").await;
    student(&pool, "1", "A", "X", true).await;
    student(&pool, "2", "B", "Y", true).await;
    let e = exam(&pool, Some("X"), 1).await;
    let b = get(&pool, e).await;
    assert_eq!(b["total"], 1);
    assert_eq!(b["rows"][0]["nisn"], "1");
    let all = exam(&pool, None, 1).await;
    assert_eq!(get(&pool, all).await["total"], 2);
}

#[sqlx::test(migrations = "./migrations")]
async fn status_siap_versi_lama_belum(pool: PgPool) {
    let app = common::app(pool.clone()).await;
    common::login_as(&app, &pool, "GURU").await;
    for (n, name) in [("1", "A"), ("2", "B"), ("3", "C")] {
        student(&pool, n, name, "X", true).await;
    }
    let e = exam(&pool, None, 3).await;
    ready(&pool, e, "1", 3).await;
    ready(&pool, e, "2", 2).await;
    let b = get(&pool, e).await;
    assert_eq!(b["ready"], 1);
    assert_eq!(b["total"], 3);
    let s: Vec<_> = b["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["status"].clone())
        .collect();
    assert_eq!(s, ["SIAP", "VERSI_LAMA", "BELUM"]);
    assert_eq!(b["rows"][1]["version"], 2);
    assert!(b["rows"][2]["version"].is_null());
}

#[sqlx::test(migrations = "./migrations")]
async fn inactive_students_excluded(pool: PgPool) {
    let app = common::app(pool.clone()).await;
    common::login_as(&app, &pool, "GURU").await;
    student(&pool, "1", "A", "X", true).await;
    student(&pool, "2", "B", "X", false).await;
    let e = exam(&pool, None, 1).await;
    assert_eq!(get(&pool, e).await["total"], 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn alert_shown_with_short_device_id(pool: PgPool) {
    let app = common::app(pool.clone()).await;
    common::login_as(&app, &pool, "GURU").await;
    student(&pool, "1", "A", "X", true).await;
    let e = exam(&pool, None, 1).await;
    sqlx::query(
        "INSERT INTO device_alerts (id,exam_id,nisn,device_id) VALUES ($1,$2,'1','abcdef123456')",
    )
    .bind(Uuid::new_v4())
    .bind(e)
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(get(&pool, e).await["rows"][0]["alertDeviceShort"], "abcdef");
}

#[sqlx::test(migrations = "./migrations")]
async fn reset_device_deletes_binding_only(pool: PgPool) {
    let app = common::app(pool.clone()).await;
    let c = common::login_as(&app, &pool, "GURU").await;
    student(&pool, "1", "A", "X", true).await;
    let e = exam(&pool, None, 1).await;
    ready(&pool, e, "1", 1).await;
    sqlx::query("INSERT INTO device_bindings (exam_id,nisn,device_id) VALUES ($1,'1','d')")
        .bind(e)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO device_alerts (id,exam_id,nisn,device_id) VALUES ($1,$2,'1','z')")
        .bind(Uuid::new_v4())
        .bind(e)
        .execute(&pool)
        .await
        .unwrap();
    let (st, _) = common::send_json(
        &app,
        Method::POST,
        &format!("/api/guru/exams/{e}/students/1/reset-device"),
        &c,
        json!({}),
    )
    .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    for (t, want) in [
        ("device_bindings", 0),
        ("exam_readiness", 1),
        ("device_alerts", 1),
    ] {
        let n: i64 = sqlx::query_scalar(&format!("SELECT count(*) FROM {t}"))
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(n, want, "{t}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn guru_only_401_without_session(pool: PgPool) {
    let app = common::app(pool).await;
    let e = Uuid::new_v4();
    let (st, _) = common::get_json(&app, &format!("/api/guru/exams/{e}/readiness"), "").await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    let (st, _) = common::send_json(
        &app,
        Method::POST,
        &format!("/api/guru/exams/{e}/students/1/reset-device"),
        "",
        json!({}),
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
}
