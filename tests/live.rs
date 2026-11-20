#![allow(non_snake_case)]
mod common;
use axum::http::StatusCode;
use sqlx::PgPool;
use uuid::Uuid;

async fn exam(pool: &PgPool) -> Uuid {
    let uid: Uuid = sqlx::query_scalar(
        "INSERT INTO users (id, username, name, role, password_hash) VALUES (gen_random_uuid(),'t','T','GURU','x') RETURNING id",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query_scalar(
        "INSERT INTO exams (id, title, start_at, end_at, created_by) VALUES (gen_random_uuid(),'E',now(),now(),$1) RETURNING id",
    )
    .bind(uid)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn student(pool: &PgPool, nisn: &str, name: &str) {
    sqlx::query(
        "INSERT INTO students (nisn, name, class_name, password_hash) VALUES ($1,$2,'XII','x')",
    )
    .bind(nisn)
    .bind(name)
    .execute(pool)
    .await
    .unwrap();
}

async fn viol(pool: &PgPool, ex: Uuid, nisn: &str, cat: &str, mins: i32) {
    sqlx::query("INSERT INTO violations (id, exam_id, nisn, category, started_at) VALUES (gen_random_uuid(),$1,$2,$3,'2026-11-20T00:00:00Z'::timestamptz + make_interval(mins => $4))")
        .bind(ex).bind(nisn).bind(cat).bind(mins)
        .execute(pool).await.unwrap();
}

async fn live(app: &axum::Router, c: &str, ex: Uuid) -> serde_json::Value {
    let (st, b) = common::get_json(app, &format!("/api/guru/exams/{ex}/live"), c).await;
    assert_eq!(st, StatusCode::OK);
    b
}

#[sqlx::test(migrations = "./migrations")]
async fn feedSortsByViolationCountDesc(pool: PgPool) {
    let app = common::app(pool.clone()).await;
    let c = common::login_as(&app, &pool, "GURU").await;
    let ex = exam(&pool).await;
    student(&pool, "1", "Ani").await;
    student(&pool, "2", "Budi").await;
    viol(&pool, ex, "1", "APP_EXIT", 1).await;
    viol(&pool, ex, "2", "APP_EXIT", 1).await;
    viol(&pool, ex, "2", "COPY_PASTE", 2).await;
    let b = live(&app, &c, ex).await;
    assert!(b["generatedAtWib"].as_str().unwrap().ends_with("WIB"));
    assert_eq!(b["rows"][0]["nisn"], "2");
    assert_eq!(b["rows"][0]["violationCount"], 2);
    assert_eq!(b["rows"][0]["lastCategory"], "COPY_PASTE");
    assert_eq!(b["rows"][0]["className"], "XII");
    assert!(b["rows"][0]["lastSeenWib"]
        .as_str()
        .unwrap()
        .ends_with("WIB"));
    assert_eq!(b["rows"][1]["nisn"], "1");
}

#[sqlx::test(migrations = "./migrations")]
async fn feedExcludesInfoFromCount(pool: PgPool) {
    let app = common::app(pool.clone()).await;
    let c = common::login_as(&app, &pool, "GURU").await;
    let ex = exam(&pool).await;
    student(&pool, "1", "Ani").await;
    viol(&pool, ex, "1", "APP_EXIT", 1).await;
    viol(&pool, ex, "1", "ROTATION", 2).await;
    viol(&pool, ex, "1", "LOW_BATTERY", 3).await;
    let b = live(&app, &c, ex).await;
    assert_eq!(b["rows"][0]["violationCount"], 1);
    assert_eq!(b["rows"][0]["lastCategory"], "LOW_BATTERY");
}

#[sqlx::test(migrations = "./migrations")]
async fn studentWithNoEventsStillListedIfHasAnswers(pool: PgPool) {
    let app = common::app(pool.clone()).await;
    let c = common::login_as(&app, &pool, "GURU").await;
    let ex = exam(&pool).await;
    student(&pool, "1", "Ani").await;
    student(&pool, "2", "Budi").await; // no rows: not listed
    sqlx::query("INSERT INTO answers (exam_id,nisn,question_id,selected,answered_at) VALUES ($1,'1',gen_random_uuid(),'x',now())")
        .bind(ex).execute(&pool).await.unwrap();
    let b = live(&app, &c, ex).await;
    assert_eq!(b["rows"].as_array().unwrap().len(), 1);
    assert_eq!(b["rows"][0]["violationCount"], 0);
    assert!(b["rows"][0]["lastCategory"].is_null());
    assert!(b["rows"][0]["lastSeenWib"].is_null());
}

#[sqlx::test(migrations = "./migrations")]
async fn rosterIncludesPresenceAndReadinessOnly(pool: PgPool) {
    let app = common::app(pool.clone()).await;
    let c = common::login_as(&app, &pool, "GURU").await;
    let ex = exam(&pool).await;
    student(&pool, "1", "Ani").await;
    student(&pool, "2", "Budi").await;
    sqlx::query("INSERT INTO exam_presence (exam_id, nisn) VALUES ($1,'1')")
        .bind(ex)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO exam_readiness (exam_id, nisn, version, device_id) VALUES ($1,'2',1,'d')",
    )
    .bind(ex)
    .execute(&pool)
    .await
    .unwrap();
    viol(&pool, ex, "1", "APP_EXIT", 1).await; // also in violations: no duplicate
    let b = live(&app, &c, ex).await;
    assert_eq!(b["rows"].as_array().unwrap().len(), 2);
    assert!(b["rows"][0]["lastSeenWib"].is_string());
    assert!(b["rows"][1]["lastSeenWib"].is_null());
}

#[sqlx::test(migrations = "./migrations")]
async fn guruOnly401WithoutSession(pool: PgPool) {
    let app = common::app(pool.clone()).await;
    let p = format!("/api/guru/exams/{}/live", Uuid::new_v4());
    assert_eq!(
        common::get_json(&app, &p, "").await.0,
        StatusCode::UNAUTHORIZED
    );
}
