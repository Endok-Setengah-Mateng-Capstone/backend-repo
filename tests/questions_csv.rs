#![allow(non_snake_case)]
mod common;
use axum::http::{Method, StatusCode};
use common::*;
use serde_json::{json, Value};
use sqlx::PgPool;

const H: &str = "soal,tipe,opsi_a,opsi_b,opsi_c,opsi_d,opsi_e,kunci,poin\n";

async fn setup(pool: &PgPool) -> (axum::Router, String, String) {
    let app = app(pool.clone()).await;
    let c = login_as(&app, pool, "GURU").await;
    let (_, v) = send_json(
        &app,
        Method::POST,
        "/api/guru/exams",
        &c,
        json!({"title":"UTS","start":"2026-11-20T07:30","end":"2026-11-20T09:30"}),
    )
    .await;
    let e = v["id"].as_str().unwrap().to_owned();
    (app, c, e)
}

async fn import(app: &axum::Router, c: &str, e: &str, csv: &str) -> (StatusCode, Value) {
    send_multipart(
        app,
        &format!("/api/guru/exams/{e}/questions/import"),
        c,
        &[("file", "q.csv", csv.as_bytes())],
    )
    .await
}

async fn count(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM questions")
        .fetch_one(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrations = "./migrations")]
async fn importAppendsAfterExistingNumbers(pool: PgPool) {
    let (app, c, e) = setup(&pool).await;
    let csv = format!(
        "\u{feff}{}Q1;PG;a;b;;;;A;\nQ2;PGK;a;b;c;;;A,C;2,5\n",
        H.replace(',', ";")
    );
    let (s, v) = import(&app, &c, &e, &csv).await;
    assert_eq!((s, &v), (StatusCode::OK, &json!({"imported":2})));
    let (s, v) = import(&app, &c, &e, &format!("{H}Q3,PG,a,b,,,,B,\n")).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (_, v) = get_json(&app, &format!("/api/guru/exams/{e}/questions"), &c).await;
    let no: Vec<_> = v
        .as_array()
        .unwrap()
        .iter()
        .map(|q| q["no"].clone())
        .collect();
    assert_eq!(no, [1, 2, 3]);
    assert_eq!(v[1]["points"], 2.5);
    assert_eq!(v[1]["options"][2]["isCorrect"], true);
}

#[sqlx::test(migrations = "./migrations")]
async fn errorMeansNoQuestionsAdded(pool: PgPool) {
    let (app, c, e) = setup(&pool).await;
    let (s, v) = import(
        &app,
        &c,
        &e,
        &format!("{H}Q1,PG,a,b,,,,A,\nQ2,PG,a,b,,,,E,\n"),
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(v["errors"][0]["line"], 3);
    assert_eq!(count(&pool).await, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn missingFileRejected(pool: PgPool) {
    let (app, c, e) = setup(&pool).await;
    let (s, v) = send_multipart(
        &app,
        &format!("/api/guru/exams/{e}/questions/import"),
        &c,
        &[("x", "", b"1")],
    )
    .await;
    assert_eq!(
        (s, &v["error"]),
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            &json!("Berkas CSV wajib diisi")
        )
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn importIntoPublishedExamRepublishes(pool: PgPool) {
    let (app, c, e) = setup(&pool).await;
    let (s, v) = import(
        &app,
        &c,
        &e,
        &format!(
            "{H}Q1,PG,a,b,,,,A,
"
        ),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v) = send_json(
        &app,
        Method::POST,
        &format!("/api/guru/exams/{e}/publish"),
        &c,
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v) = import(
        &app,
        &c,
        &e,
        &format!(
            "{H}Q2,PG,a,b,,,,B,
"
        ),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (_, v) = get_json(&app, &format!("/api/guru/exams/{e}"), &c).await;
    assert_eq!(
        (v["status"].as_str(), v["version"].as_i64()),
        (Some("PUBLISHED"), Some(2))
    );
    assert_eq!(count(&pool).await, 2);
}
