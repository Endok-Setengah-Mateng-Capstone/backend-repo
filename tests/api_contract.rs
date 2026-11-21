#![allow(non_snake_case)]
mod common;
use axum::http::{Method, StatusCode};
use backend::guru::auth::session_key;
use common::{api_json, app, get_json, login_as};
use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

// Same bytes the Android SyncItem serializer produces; copied to the Android test resources.
const FIXTURE: &str = include_str!("../fixtures/sync_batch.json");
const EXAM: &str = "11111111-1111-4111-8111-111111111111";
const QUESTION: &str = "22222222-2222-4222-8222-222222222222";
const OPTION: &str = "33333333-3333-4333-8333-333333333331";

#[sqlx::test(migrations = "./migrations")]
async fn androidFixtureBatchRoundTrips(pool: PgPool) {
    let app = app(pool.clone()).await;
    let guru = login_as(&app, &pool, "GURU").await;
    let uid: Uuid = sqlx::query_scalar("SELECT id FROM users LIMIT 1")
        .fetch_one(&pool)
        .await
        .unwrap();
    let (e, q, o): (Uuid, Uuid, Uuid) = (
        EXAM.parse().unwrap(),
        QUESTION.parse().unwrap(),
        OPTION.parse().unwrap(),
    );
    sqlx::query("INSERT INTO exams (id, title, start_at, end_at, status, created_by, class_name) VALUES ($1,'E','2026-11-20T00:00:00Z','2026-11-20T02:00:00Z','PUBLISHED',$2,'XII-A')")
        .bind(e).bind(uid).execute(&pool).await.unwrap();
    sqlx::query(
        "INSERT INTO questions (id, exam_id, no, text, qtype) VALUES ($1,$2,1,'q','SINGLE')",
    )
    .bind(q)
    .bind(e)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO options (id, question_id, ord, text, is_correct) VALUES ($1,$2,0,'o',true)",
    )
    .bind(o)
    .bind(q)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO students (nisn, name, class_name, password_hash) VALUES ('111','Ani','XII-A','x')")
        .execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO student_sessions (token_hash, nisn, expires_at) VALUES ($1,'111', now() + interval '1 day')")
        .bind(session_key("tok")).execute(&pool).await.unwrap();

    let body: Value = serde_json::from_str(FIXTURE).unwrap();
    let ids: Vec<Value> = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].clone())
        .collect();
    assert_eq!(ids.len(), 3);
    let (s, v) = api_json(&app, Method::POST, "/sync", "tok", Some(body)).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["acceptedIds"], Value::Array(ids));
    let rejected: i64 = sqlx::query_scalar("SELECT count(*) FROM rejected_items")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(rejected, 0);

    let (s, v) = get_json(&app, &format!("/api/guru/exams/{EXAM}/review"), &guru).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v.as_array().unwrap().len(), 1);
    assert_eq!(
        (v[0]["category"].as_str(), v[0]["durationMs"].as_i64()),
        (Some("APP_EXIT"), Some(4200))
    );
    assert_eq!(v[0]["nisn"], "111");

    let (s, v) = get_json(&app, &format!("/api/guru/exams/{EXAM}/results"), &guru).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        (v[0]["correct"].as_i64(), v[0]["total"].as_i64()),
        (Some(1), Some(1))
    );
    assert_eq!(v[0]["status"], "SUDAH_KUMPUL");
    assert_eq!(v[0]["violationCount"], 1);
}
