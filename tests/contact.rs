#![allow(non_snake_case)]
mod common;
use axum::http::StatusCode;
use backend::guru::review::{contact_state, ContactState};
use chrono::{Duration, Utc};
use sqlx::PgPool;
use uuid::Uuid;

#[test]
fn contactStateBoundaries() {
    let now = Utc::now();
    let s = |secs, had| contact_state(Some(now - Duration::seconds(secs)), had, now);
    assert_eq!(s(120, true), ContactState::Terhubung);
    assert_eq!(s(121, true), ContactState::Terputus);
    assert_eq!(s(0, true), ContactState::Terhubung);
    assert_eq!(s(10, false), ContactState::TidakPernah);
    assert_eq!(contact_state(None, true, now), ContactState::TidakPernah);
    assert_eq!(
        serde_json::to_string(&ContactState::TidakPernah).unwrap(),
        "\"TIDAK_PERNAH\""
    );
}

/// Exam window [now-1h, now+1h] unless overridden (hours relative to now).
async fn exam(pool: &PgPool, start_h: i32, end_h: i32) -> Uuid {
    let uid = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, username, name, role, password_hash) VALUES ($1,$2,'G','GURU','x')",
    )
    .bind(uid)
    .bind(format!("u-{uid}"))
    .execute(pool)
    .await
    .unwrap();
    sqlx::query_scalar("INSERT INTO exams (id,title,start_at,end_at,created_by) VALUES (gen_random_uuid(),'E',now()+make_interval(hours=>$1),now()+make_interval(hours=>$2),$3) RETURNING id")
        .bind(start_h).bind(end_h).bind(uid).fetch_one(pool).await.unwrap()
}

async fn student(pool: &PgPool, nisn: &str, name: &str) {
    sqlx::query(
        "INSERT INTO students (nisn,name,class_name,password_hash) VALUES ($1,$2,'XII','x')",
    )
    .bind(nisn)
    .bind(name)
    .execute(pool)
    .await
    .unwrap();
}

/// Presence with last_seen = now() + secs_offset seconds.
async fn presence(pool: &PgPool, ex: Uuid, nisn: &str, secs: i32) {
    sqlx::query("INSERT INTO exam_presence (exam_id,nisn,last_seen) VALUES ($1,$2,now()+make_interval(secs=>$3))")
        .bind(ex).bind(nisn).bind(secs).execute(pool).await.unwrap();
}

async fn ready(pool: &PgPool, ex: Uuid, nisn: &str) {
    sqlx::query("INSERT INTO exam_readiness (exam_id,nisn,version,device_id) VALUES ($1,$2,1,'d')")
        .bind(ex)
        .bind(nisn)
        .execute(pool)
        .await
        .unwrap();
}

async fn viol(pool: &PgPool, ex: Uuid, nisn: &str, cat: &str, secs: i32) {
    sqlx::query("INSERT INTO violations (id,exam_id,nisn,category,started_at,server_received_at) VALUES (gen_random_uuid(),$1,$2,$3,now(),now()+make_interval(secs=>$4))")
        .bind(ex).bind(nisn).bind(cat).bind(secs).execute(pool).await.unwrap();
}

async fn get(app: &axum::Router, c: &str, path: String) -> serde_json::Value {
    let (st, b) = common::get_json(app, &path, c).await;
    assert_eq!(st, StatusCode::OK);
    b
}

#[sqlx::test(migrations = "./migrations")]
async fn neverContactedFlagged(pool: PgPool) {
    let app = common::app(pool.clone()).await;
    let c = common::login_as(&app, &pool, "GURU").await;
    let ex = exam(&pool, -1, 1).await;
    student(&pool, "1", "Ani").await;
    ready(&pool, ex, "1").await;
    let b = get(&app, &c, format!("/api/guru/exams/{ex}/live")).await;
    assert_eq!(b["rows"][0]["contact"], "TIDAK_PERNAH");
    let r = get(&app, &c, format!("/api/guru/exams/{ex}/results")).await;
    assert_eq!(r[0]["noContactDuringExam"], true);
}

#[sqlx::test(migrations = "./migrations")]
async fn lastSeenOlderThanTwoMinutesIsTerputus(pool: PgPool) {
    let app = common::app(pool.clone()).await;
    let c = common::login_as(&app, &pool, "GURU").await;
    let ex = exam(&pool, -1, 1).await;
    student(&pool, "1", "Ani").await;
    student(&pool, "2", "Budi").await;
    presence(&pool, ex, "1", -180).await;
    presence(&pool, ex, "2", -10).await;
    let b = get(&app, &c, format!("/api/guru/exams/{ex}/live")).await;
    // disconnected sorts first even with fewer violations
    assert_eq!(b["rows"][0]["nisn"], "1");
    assert_eq!(b["rows"][0]["contact"], "TERPUTUS");
    assert_eq!(b["rows"][1]["contact"], "TERHUBUNG");
    let r = get(&app, &c, format!("/api/guru/exams/{ex}/results")).await;
    assert_eq!(r[0]["noContactDuringExam"], false);
}

#[sqlx::test(migrations = "./migrations")]
async fn presenceAfterEndDoesNotCountAsContact(pool: PgPool) {
    let app = common::app(pool.clone()).await;
    let c = common::login_as(&app, &pool, "GURU").await;
    // window ended 2h..1h ago; contact happens now, i.e. after end
    let ex = exam(&pool, -2, -1).await;
    student(&pool, "1", "Ani").await;
    student(&pool, "2", "Budi").await;
    presence(&pool, ex, "1", 0).await;
    viol(&pool, ex, "2", "APP_EXIT", 0).await;
    let b = get(&app, &c, format!("/api/guru/exams/{ex}/live")).await;
    assert!(b["rows"]
        .as_array()
        .unwrap()
        .iter()
        .all(|r| r["contact"] == "TIDAK_PERNAH"));
    let r = get(&app, &c, format!("/api/guru/exams/{ex}/results")).await;
    assert!(r
        .as_array()
        .unwrap()
        .iter()
        .all(|r| r["noContactDuringExam"] == true));
}

#[sqlx::test(migrations = "./migrations")]
async fn connectedStudentWithZeroViolationsListed(pool: PgPool) {
    let app = common::app(pool.clone()).await;
    let c = common::login_as(&app, &pool, "GURU").await;
    let ex = exam(&pool, -1, 1).await;
    student(&pool, "1", "Ani").await;
    presence(&pool, ex, "1", -5).await;
    let b = get(&app, &c, format!("/api/guru/exams/{ex}/live")).await;
    assert_eq!(b["rows"].as_array().unwrap().len(), 1);
    assert_eq!(b["rows"][0]["contact"], "TERHUBUNG");
    assert_eq!(b["rows"][0]["violationCount"], 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn clockUnverifiedCountShownInResults(pool: PgPool) {
    let app = common::app(pool.clone()).await;
    let c = common::login_as(&app, &pool, "GURU").await;
    let ex = exam(&pool, -1, 1).await;
    student(&pool, "1", "Ani").await;
    viol(&pool, ex, "1", "CLOCK_UNVERIFIED", -30).await;
    viol(&pool, ex, "1", "CLOCK_UNVERIFIED", -20).await;
    viol(&pool, ex, "1", "APP_EXIT", -10).await;
    let r = get(&app, &c, format!("/api/guru/exams/{ex}/results")).await;
    assert_eq!(r[0]["clockUnverifiedCount"], 2);
    assert_eq!(r[0]["violationCount"], 1);
    assert_eq!(r[0]["noContactDuringExam"], false);
}

#[sqlx::test(migrations = "./migrations")]
async fn presenceSpanningEndStillCountsAsContact(pool: PgPool) {
    let app = common::app(pool.clone()).await;
    let c = common::login_as(&app, &pool, "GURU").await;
    let ex = exam(&pool, -2, -1).await; // ended an hour ago
    student(&pool, "1", "Ani").await;
    // online during the exam (first_seen in window), last heartbeat/sync after end
    sqlx::query("INSERT INTO exam_presence (exam_id,nisn,first_seen,last_seen) VALUES ($1,'1',now()-interval '90 minutes',now())")
        .bind(ex).execute(&pool).await.unwrap();
    let b = get(&app, &c, format!("/api/guru/exams/{ex}/live")).await;
    assert_ne!(b["rows"][0]["contact"], "TIDAK_PERNAH");
    let r = get(&app, &c, format!("/api/guru/exams/{ex}/results")).await;
    assert_eq!(r[0]["noContactDuringExam"], false);
}
