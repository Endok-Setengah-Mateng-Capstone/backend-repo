#![allow(non_snake_case)]
mod common;
use axum::{
    body::Body,
    http::{header, Method, Request, StatusCode},
};
use common::*;
use serde_json::{json, Value};
use sqlx::PgPool;
use tower::ServiceExt;

async fn exam(app: &axum::Router, c: &str) -> String {
    let (_, v) = send_json(
        app,
        Method::POST,
        "/api/guru/exams",
        c,
        json!({"title":"UTS","start":"2026-11-20T07:30","end":"2026-11-20T09:30"}),
    )
    .await;
    v["id"].as_str().unwrap().to_owned()
}

fn jpeg() -> Vec<u8> {
    let mut b = vec![0xFF, 0xD8, 0xFF, 0xE0];
    b.extend_from_slice(b"JFIFdata");
    b
}

type Part<'a> = (&'a str, &'a str, &'a [u8]);

async fn post_q(
    app: &axum::Router,
    c: &str,
    exam: &str,
    extra: &[Part<'_>],
) -> (StatusCode, Value) {
    let mut parts: Vec<Part> = vec![
        ("text", "", b"Soal?"),
        ("option_text", "", b"A"),
        ("option_text", "", b"B"),
    ];
    parts.extend_from_slice(extra);
    send_multipart(app, &format!("/api/guru/exams/{exam}/questions"), c, &parts).await
}

async fn setup(pool: &PgPool) -> (axum::Router, String, String) {
    let app = app(pool.clone()).await;
    let c = login_as(&app, pool, "GURU").await;
    let e = exam(&app, &c).await;
    (app, c, e)
}

const SINGLE0: [Part<'static>; 2] = [("qtype", "", b"SINGLE"), ("correct", "", b"0")];

#[sqlx::test(migrations = "./migrations")]
async fn singleWithTwoCorrectRejected422(pool: PgPool) {
    let (app, c, e) = setup(&pool).await;
    let (s, v) = post_q(
        &app,
        &c,
        &e,
        &[
            ("qtype", "", b"SINGLE"),
            ("correct", "", b"0"),
            ("correct", "", b"1"),
        ],
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        v["error"],
        "Soal pilihan tunggal harus punya tepat satu kunci"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn multiWithZeroCorrectRejected422(pool: PgPool) {
    let (app, c, e) = setup(&pool).await;
    let (s, _) = post_q(&app, &c, &e, &[("qtype", "", b"MULTI")]).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
}

#[sqlx::test(migrations = "./migrations")]
async fn renamedExeAsPngRejected(pool: PgPool) {
    let (app, c, e) = setup(&pool).await;
    let mut p = SINGLE0.to_vec();
    p.push(("image", "a.png", b"MZ\x90\x00"));
    let (s, v) = post_q(&app, &c, &e, &p).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(v["error"], "Gambar harus JPEG atau PNG");
}

#[sqlx::test(migrations = "./migrations")]
async fn imageOver300KbRejected(pool: PgPool) {
    let (app, c, e) = setup(&pool).await;
    let mut big = jpeg();
    big.resize(307201, 0);
    let mut p = SINGLE0.to_vec();
    p.push(("image", "a.jpg", &big));
    let (s, v) = post_q(&app, &c, &e, &p).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(v["error"], "Gambar maksimal 300 KB");
    big.truncate(307200);
    let mut p = SINGLE0.to_vec();
    p.push(("image", "a.jpg", &big));
    let (s, _) = post_q(&app, &c, &e, &p).await;
    assert_eq!(s, StatusCode::CREATED);
}

#[sqlx::test(migrations = "./migrations")]
async fn deleteRenumbersContiguously(pool: PgPool) {
    let (app, c, e) = setup(&pool).await;
    let mut ids = vec![];
    for _ in 0..3 {
        let (s, v) = post_q(
            &app,
            &c,
            &e,
            &[("qtype", "", b"SINGLE"), ("correct", "", b"1")],
        )
        .await;
        assert_eq!(s, StatusCode::CREATED);
        ids.push(v["id"].as_str().unwrap().to_owned());
    }
    let (s, _) = send_json(
        &app,
        Method::DELETE,
        &format!("/api/guru/questions/{}", ids[0]),
        &c,
        json!(null),
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, v) = get_json(&app, &format!("/api/guru/exams/{e}/questions"), &c).await;
    assert_eq!(s, StatusCode::OK);
    let nos: Vec<i64> = v
        .as_array()
        .unwrap()
        .iter()
        .map(|q| q["no"].as_i64().unwrap())
        .collect();
    assert_eq!(nos, [1, 2]);
    assert_eq!(v[0]["id"], ids[1]);
    assert_eq!(v[0]["options"][1]["isCorrect"], true);
}

#[sqlx::test(migrations = "./migrations")]
async fn jpegAcceptedAndServedWithMime(pool: PgPool) {
    let (app, c, e) = setup(&pool).await;
    let img = jpeg();
    let mut p = SINGLE0.to_vec();
    p.push(("image", "a.jpg", &img));
    let (s, v) = post_q(&app, &c, &e, &p).await;
    assert_eq!(s, StatusCode::CREATED);
    assert_eq!(v["hasImage"], true);
    let id = v["id"].as_str().unwrap();
    let uri = format!("/api/guru/questions/{id}/image");
    let res = app
        .clone()
        .oneshot(
            Request::get(&uri)
                .header(header::COOKIE, &c)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()[header::CONTENT_TYPE], "image/jpeg");
    let (s, v) = send_multipart_as(
        &app,
        Method::PUT,
        &format!("/api/guru/questions/{id}"),
        &c,
        &[
            ("text", "", b"Baru"),
            ("qtype", "", b"SINGLE"),
            ("option_text", "", b"A"),
            ("option_text", "", b"B"),
            ("correct", "", b"1"),
            ("remove_image", "", b"1"),
        ],
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["hasImage"], false);
    assert_eq!(v["text"], "Baru");
    let (s, _) = get_json(&app, &uri, &c).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "./migrations")]
async fn pointsDefaultOneAndOutOfRangeRejected(pool: PgPool) {
    let (app, c, e) = setup(&pool).await;
    let (_, v) = post_q(&app, &c, &e, &SINGLE0).await;
    assert_eq!(v["points"], 1.0);
    for bad in ["0", "101", "1.234", "abc", "-1"] {
        let mut p = SINGLE0.to_vec();
        p.push(("points", "", bad.as_bytes()));
        let (s, v) = post_q(&app, &c, &e, &p).await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
        assert_eq!(
            v["error"],
            "Bobot soal harus lebih dari 0 dan paling besar 100"
        );
    }
    for ok in ["2.5", "2,5"] {
        let mut p = SINGLE0.to_vec();
        p.push(("points", "", ok.as_bytes()));
        let (s, v) = post_q(&app, &c, &e, &p).await;
        assert_eq!(
            (s, v["points"].as_f64()),
            (StatusCode::CREATED, Some(2.5)),
            "{ok}"
        );
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn editingPublishedExamQuestionsConflicts409(pool: PgPool) {
    let (app, c, e) = setup(&pool).await;
    let (_, v) = post_q(&app, &c, &e, &SINGLE0).await;
    let id = v["id"].as_str().unwrap();
    sqlx::query("UPDATE exams SET status='PUBLISHED' WHERE id=$1::uuid")
        .bind(&e)
        .execute(&pool)
        .await
        .unwrap();
    let (s, v) = post_q(&app, &c, &e, &SINGLE0).await;
    assert_eq!(s, StatusCode::CONFLICT);
    assert_eq!(v["error"], "Batalkan terbit dulu sebelum mengubah soal");
    let (s, _) = send_json(
        &app,
        Method::DELETE,
        &format!("/api/guru/questions/{id}"),
        &c,
        json!(null),
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT);
}
