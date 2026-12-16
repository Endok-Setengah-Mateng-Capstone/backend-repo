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

fn encode_jpeg(img: &image::RgbImage, quality: u8) -> Vec<u8> {
    let mut out = vec![];
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality)
        .encode_image(img)
        .unwrap();
    out
}

/// Small real JPEG: the server decodes uploads, so magic bytes alone are not enough.
fn jpeg() -> Vec<u8> {
    encode_jpeg(
        &image::RgbImage::from_pixel(8, 8, image::Rgb([200, 30, 30])),
        90,
    )
}

/// Phone-photo-like JPEG over the default 2 MB body limit but under 5 MB.
fn big_photo() -> Vec<u8> {
    let mut seed = 11u32;
    let img = image::RgbImage::from_fn(3000, 2400, |x, y| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let n = (seed >> 28) as u8;
        image::Rgb([(x % 256) as u8 ^ n, (y % 256) as u8 ^ n, n.wrapping_mul(8)])
    });
    let b = encode_jpeg(&img, 85);
    assert!(
        b.len() > 2_500_000 && b.len() <= 5 * 1024 * 1024,
        "fixture size {}",
        b.len()
    );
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
async fn imageOver5MbRejected(pool: PgPool) {
    let (app, c, e) = setup(&pool).await;
    let mut big = jpeg();
    big.resize(5 * 1024 * 1024 + 1, 0);
    let mut p = SINGLE0.to_vec();
    p.push(("image", "a.jpg", &big));
    let (s, v) = post_q(&app, &c, &e, &p).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(v["error"], "Gambar maksimal 5 MB");
    // trailing bytes after the JPEG end marker are ignored by the decoder
    big.truncate(5 * 1024 * 1024);
    let mut p = SINGLE0.to_vec();
    p.push(("image", "a.jpg", &big));
    let (s, _) = post_q(&app, &c, &e, &p).await;
    assert_eq!(s, StatusCode::CREATED);
}

#[sqlx::test(migrations = "./migrations")]
async fn corruptImageRejected422(pool: PgPool) {
    let (app, c, e) = setup(&pool).await;
    let mut p = SINGLE0.to_vec();
    p.push(("image", "a.jpg", b"\xFF\xD8\xFF\xE0 not a real jpeg"));
    let (s, v) = post_q(&app, &c, &e, &p).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(v["error"], "Gambar rusak atau tidak bisa dibaca");
}

#[sqlx::test(migrations = "./migrations")]
async fn five_mb_upload_accepted_on_create_and_update(pool: PgPool) {
    let (app, c, e) = setup(&pool).await;
    let photo = big_photo();
    let mut p = SINGLE0.to_vec();
    p.push(("image", "foto.jpg", &photo));
    let (s, v) = post_q(&app, &c, &e, &p).await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    let id = v["id"].as_str().unwrap().to_owned();
    let (s, v) = send_multipart_as(
        &app,
        Method::PUT,
        &format!("/api/guru/questions/{id}"),
        &c,
        &[
            ("text", "", b"Soal?"),
            ("qtype", "", b"SINGLE"),
            ("option_text", "", b"A"),
            ("option_text", "", b"B"),
            ("correct", "", b"0"),
            ("image", "foto.jpg", &photo),
        ],
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let res = app
        .clone()
        .oneshot(
            Request::get(format!("/api/guru/questions/{id}/image"))
                .header(header::COOKIE, &c)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.headers()[header::CONTENT_TYPE], "image/jpeg");
    let body = axum::body::to_bytes(res.into_body(), usize::MAX)
        .await
        .unwrap();
    let stored = image::load_from_memory(&body).unwrap();
    assert_eq!((stored.width(), stored.height()), (1280, 1024));
    assert!(body.len() < photo.len() / 4);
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
    assert_eq!(res.headers()["x-content-type-options"], "nosniff");
    let body = axum::body::to_bytes(res.into_body(), usize::MAX)
        .await
        .unwrap();
    assert_eq!(body.as_ref(), img.as_slice());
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
async fn editKeepsOptionIdsForSameOrd(pool: PgPool) {
    let (app, c, e) = setup(&pool).await;
    let (_, v) = post_q(&app, &c, &e, &SINGLE0).await;
    let id = v["id"].as_str().unwrap();
    let ids: Vec<Value> = v["options"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["id"].clone())
        .collect();
    let put = |parts: Vec<Part<'static>>| {
        let (app, c, uri) = (app.clone(), c.clone(), format!("/api/guru/questions/{id}"));
        async move { send_multipart_as(&app, Method::PUT, &uri, &c, &parts).await }
    };
    let (s, v) = put(vec![
        ("text", "", b"Baru"),
        ("qtype", "", b"SINGLE"),
        ("option_text", "", b"A2"),
        ("option_text", "", b"B2"),
        ("option_text", "", b"C2"),
        ("correct", "", b"1"),
    ])
    .await;
    assert_eq!(s, StatusCode::OK);
    let o = v["options"].as_array().unwrap();
    assert_eq!(
        (o[0]["id"].clone(), o[1]["id"].clone()),
        (ids[0].clone(), ids[1].clone())
    );
    assert_eq!(
        (o[0]["text"].as_str(), o[1]["isCorrect"].as_bool(), o.len()),
        (Some("A2"), Some(true), 3)
    );
    let (_, v) = put(vec![
        ("text", "", b"Baru"),
        ("qtype", "", b"SINGLE"),
        ("option_text", "", b"A2"),
        ("option_text", "", b"B2"),
        ("correct", "", b"0"),
    ])
    .await;
    assert_eq!(v["options"].as_array().unwrap().len(), 2);
    assert_eq!(v["options"][0]["id"], ids[0]);
}

#[sqlx::test(migrations = "./migrations")]
async fn imageWithoutCookieIs401(pool: PgPool) {
    let (app, _, _) = setup(&pool).await;
    let (s, _) = get_json(
        &app,
        &format!("/api/guru/questions/{}/image", uuid::Uuid::new_v4()),
        "",
    )
    .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrations = "./migrations")]
async fn correctIndexOutOfRangeRejected422(pool: PgPool) {
    let (app, c, e) = setup(&pool).await;
    let (s, _) = post_q(
        &app,
        &c,
        &e,
        &[("qtype", "", b"SINGLE"), ("correct", "", b"5")],
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
}
