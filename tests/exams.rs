#![allow(non_snake_case)]
mod common;
use axum::http::{Method, StatusCode};
use backend::time::{fmt_wib, wib_to_utc};
use common::*;
use serde_json::{json, Value};
use sqlx::PgPool;

fn body(extra: Value) -> Value {
    let mut b =
        json!({"title":"UTS","subject":"MTK","start":"2026-11-20T07:30","end":"2026-11-20T09:30"});
    for (k, v) in extra.as_object().unwrap() {
        b[k] = v.clone();
    }
    b
}

async fn create(app: &axum::Router, c: &str, extra: Value) -> (StatusCode, Value) {
    send_json(app, Method::POST, "/api/guru/exams", c, body(extra)).await
}

#[test]
fn timeHelpers() {
    let u = wib_to_utc("2026-11-20T07:30").unwrap();
    assert_eq!(u.to_rfc3339(), "2026-11-20T00:30:00+00:00");
    assert_eq!(fmt_wib(u), "20/11/2026 07:30 WIB");
    for bad in [
        "",
        "2026-11-20",
        "20/11/2026 07:30",
        "2026-13-40T07:30",
        "x",
    ] {
        assert!(wib_to_utc(bad).is_err(), "{bad}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn wibInputStoredAsUtc(pool: PgPool) {
    let app = app(pool.clone()).await;
    let c = login_as(&app, &pool, "GURU").await;
    let (s, v) = create(&app, &c, json!({})).await;
    assert_eq!(s, StatusCode::CREATED);
    assert_eq!(v["start"], "2026-11-20T07:30");
    assert_eq!(v["startAt"], 1795134600000i64);
    let id: uuid::Uuid = v["id"].as_str().unwrap().parse().unwrap();
    let h: i32 = sqlx::query_scalar(
        "SELECT EXTRACT(HOUR FROM start_at AT TIME ZONE 'UTC')::int FROM exams WHERE id=$1",
    )
    .bind(id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(h, 0);
    assert!(v["token"].is_null());
    assert_eq!(v["questionCount"], 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn endBeforeStartRejected422(pool: PgPool) {
    let app = app(pool.clone()).await;
    let c = login_as(&app, &pool, "GURU").await;
    let (s, v) = create(&app, &c, json!({"end":"2026-11-20T07:30"})).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(v["error"], "Waktu selesai harus setelah waktu mulai");
    let (s, v) = create(&app, &c, json!({"title":"  "})).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(v["error"], "Judul wajib diisi");
    let (s, v) = create(&app, &c, json!({"start":"bad"})).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(v["error"], "Format waktu tidak valid");
}

#[sqlx::test(migrations = "./migrations")]
async fn listReturnsWibStrings(pool: PgPool) {
    let app = app(pool.clone()).await;
    let c = login_as(&app, &pool, "GURU").await;
    create(&app, &c, json!({})).await;
    let (s, v) = get_json(&app, "/api/guru/exams", &c).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v[0]["startWib"], "20/11/2026 07:30 WIB");
    assert_eq!(v[0]["endWib"], "20/11/2026 09:30 WIB");
    let (s, _) = get_json(&app, "/api/guru/exams", "").await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrations = "./migrations")]
async fn cannotDeletePublishedExam409(pool: PgPool) {
    let app = app(pool.clone()).await;
    let c = login_as(&app, &pool, "GURU").await;
    let (_, v) = create(&app, &c, json!({})).await;
    let id = v["id"].as_str().unwrap();
    let p = format!("/api/guru/exams/{id}");
    sqlx::query("UPDATE exams SET status='PUBLISHED' WHERE id=$1::uuid")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    let (s, v) = send_json(&app, Method::DELETE, &p, &c, json!({})).await;
    assert_eq!(s, StatusCode::CONFLICT);
    assert_eq!(
        v["error"],
        "Ujian yang sudah dipublikasikan tidak bisa dihapus"
    );
    sqlx::query("UPDATE exams SET status='DRAFT' WHERE id=$1::uuid")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    let (s, _) = send_json(&app, Method::DELETE, &p, &c, json!({})).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, _) = get_json(&app, &p, &c).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "./migrations")]
async fn shuffleFlagsAndClassPersisted(pool: PgPool) {
    let app = app(pool.clone()).await;
    let c = login_as(&app, &pool, "GURU").await;
    let (_, v) = create(&app, &c, json!({})).await;
    assert_eq!(v["shuffleQuestions"], false);
    assert_eq!(v["shuffleOptions"], false);
    assert!(v["className"].is_null());
    let (_, v) = create(
        &app,
        &c,
        json!({"shuffleQuestions":true,"shuffleOptions":true,"className":"XII IPA 1"}),
    )
    .await;
    assert_eq!(v["shuffleQuestions"], true);
    assert_eq!(v["className"], "XII IPA 1");
    let p = format!("/api/guru/exams/{}", v["id"].as_str().unwrap());
    let (s, v) = send_json(&app, Method::PUT, &p, &c, body(json!({"className":"  "}))).await;
    assert_eq!(s, StatusCode::OK);
    assert!(v["className"].is_null());
    assert_eq!(v["shuffleQuestions"], false);
}

#[sqlx::test(migrations = "./migrations")]
async fn editingPublishedExamRejected409(pool: PgPool) {
    let app = app(pool.clone()).await;
    let c = login_as(&app, &pool, "GURU").await;
    let (_, v) = create(&app, &c, json!({})).await;
    let id = v["id"].as_str().unwrap();
    sqlx::query("UPDATE exams SET status='PUBLISHED', version=1 WHERE id=$1::uuid")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    let p = format!("/api/guru/exams/{id}");
    let (s, v) = send_json(&app, Method::PUT, &p, &c, body(json!({"title":"Baru"}))).await;
    assert_eq!(s, StatusCode::CONFLICT);
    assert_eq!(v["error"], "Batalkan terbit dulu sebelum mengubah ujian");
    let t: String = sqlx::query_scalar("SELECT title FROM exams WHERE id=$1::uuid")
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(t, "UTS");
}

#[sqlx::test(migrations = "./migrations")]
async fn unknownOrMalformedIdIs404(pool: PgPool) {
    let app = app(pool.clone()).await;
    let c = login_as(&app, &pool, "GURU").await;
    for id in ["not-a-uuid", "00000000-0000-4000-8000-000000000000"] {
        let p = format!("/api/guru/exams/{id}");
        assert_eq!(get_json(&app, &p, &c).await.0, StatusCode::NOT_FOUND);
        assert_eq!(
            send_json(&app, Method::PUT, &p, &c, body(json!({})))
                .await
                .0,
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            send_json(&app, Method::DELETE, &p, &c, json!({})).await.0,
            StatusCode::NOT_FOUND
        );
    }
}
