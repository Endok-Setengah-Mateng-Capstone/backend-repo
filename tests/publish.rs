#![allow(non_snake_case)]
mod common;
use axum::http::{Method, StatusCode};
use backend::{
    crypto::{open, Envelope},
    guru::publish::generate_token,
};
use common::*;
use serde_json::{json, Value};
use sqlx::PgPool;

type Part<'a> = (&'a str, &'a str, &'a [u8]);

async fn setup(pool: &PgPool) -> (axum::Router, String, String) {
    let app = app(pool.clone()).await;
    let c = login_as(&app, pool, "GURU").await;
    let (_, v) = send_json(
        &app,
        Method::POST,
        "/api/guru/exams",
        &c,
        json!({"title":"UTS","start":"2026-11-20T07:30","end":"2026-11-20T09:30","shuffleQuestions":true,"shuffleOptions":true}),
    )
    .await;
    let e = v["id"].as_str().unwrap().to_owned();
    (app, c, e)
}

async fn add_q(app: &axum::Router, c: &str, e: &str, extra: &[Part<'_>]) -> Value {
    let mut parts: Vec<Part> = vec![
        ("text", "", b"Soal?"),
        ("qtype", "", b"SINGLE"),
        ("option_text", "", b"A"),
        ("option_text", "", b"B"),
        ("correct", "", b"0"),
    ];
    parts.extend_from_slice(extra);
    let (s, v) = send_multipart(app, &format!("/api/guru/exams/{e}/questions"), c, &parts).await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    v
}

async fn act(app: &axum::Router, c: &str, e: &str, what: &str) -> (StatusCode, Value) {
    send_json(
        app,
        Method::POST,
        &format!("/api/guru/exams/{e}/{what}"),
        c,
        json!({}),
    )
    .await
}

async fn package(pool: &PgPool, e: &str, version: i32) -> Envelope {
    let v: Value = sqlx::query_scalar(
        "SELECT envelope FROM exam_packages WHERE exam_id=$1::uuid AND version=$2",
    )
    .bind(e)
    .bind(version)
    .fetch_one(pool)
    .await
    .unwrap();
    serde_json::from_value(v).unwrap()
}

#[sqlx::test(migrations = "./migrations")]
async fn publishWithZeroQuestionsRefused(pool: PgPool) {
    let (app, c, e) = setup(&pool).await;
    let (s, v) = act(&app, &c, &e, "publish").await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(v["error"], "Ujian belum punya soal");
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM exam_packages")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn publishRefusesQuestionWithoutValidKeyAndBadSchedule(pool: PgPool) {
    let (app, c, e) = setup(&pool).await;
    add_q(&app, &c, &e, &[]).await;
    add_q(&app, &c, &e, &[]).await;
    sqlx::query(
        "UPDATE options SET is_correct=false WHERE question_id=(SELECT id FROM questions WHERE exam_id=$1::uuid AND no=2)",
    )
    .bind(&e)
    .execute(&pool)
    .await
    .unwrap();
    let (s, v) = act(&app, &c, &e, "publish").await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(v["error"], "Soal no 2 belum punya kunci jawaban yang valid");
    sqlx::query("DELETE FROM questions WHERE no=2")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE exams SET end_at=start_at WHERE id=$1::uuid")
        .bind(&e)
        .execute(&pool)
        .await
        .unwrap();
    let (s, v) = act(&app, &c, &e, "publish").await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(v["error"], "Waktu selesai harus setelah waktu mulai");
}

#[sqlx::test(migrations = "./migrations")]
async fn publishStoresEnvelopeThatOpensWithToken(pool: PgPool) {
    let (app, c, e) = setup(&pool).await;
    add_q(&app, &c, &e, &[]).await;
    let (s, v) = act(&app, &c, &e, "publish").await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(
        (v["status"].as_str(), v["version"].as_i64()),
        (Some("PUBLISHED"), Some(1))
    );
    let token = v["token"].as_str().unwrap();
    assert_eq!(token.len(), 12);
    let env = package(&pool, &e, 1).await;
    // 2026-11-20 07:30 WIB = 00:30 UTC
    assert_eq!(env.start_at, 1_795_134_600_000);
    assert_eq!(env.start_at, v["startAt"].as_i64().unwrap());
    assert_eq!(env.end_at, v["endAt"].as_i64().unwrap());
    let content = open(&env, token).unwrap();
    assert_eq!(content.questions.len(), 1);
    assert_eq!(content.questions[0].options.len(), 2);
    // unpublish keeps token and version
    let (s, v2) = act(&app, &c, &e, "unpublish").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        (
            v2["status"].as_str(),
            v2["version"].as_i64(),
            v2["token"].as_str()
        ),
        (Some("DRAFT"), Some(1), Some(token))
    );
    let (_, v3) = act(&app, &c, &e, "publish").await;
    assert_eq!(
        (v3["version"].as_i64(), v3["token"].as_str()),
        (Some(2), Some(token))
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn regenerateTokenBumpsVersionAndOldTokenFails(pool: PgPool) {
    let (app, c, e) = setup(&pool).await;
    add_q(&app, &c, &e, &[]).await;
    let (s, _) = act(&app, &c, &e, "regenerate-token").await;
    assert_eq!(s, StatusCode::CONFLICT);
    let (_, v) = act(&app, &c, &e, "publish").await;
    let old = v["token"].as_str().unwrap().to_owned();
    let (s, v) = act(&app, &c, &e, "regenerate-token").await;
    assert_eq!(s, StatusCode::OK);
    let new = v["token"].as_str().unwrap();
    assert_eq!(v["version"], 2);
    assert_ne!(new, old);
    let env = package(&pool, &e, 2).await;
    assert!(open(&env, &old).is_err());
    assert!(open(&env, new).is_ok());
}

#[sqlx::test(migrations = "./migrations")]
async fn editingPublishedQuestionBumpsVersion(pool: PgPool) {
    let (app, c, e) = setup(&pool).await;
    let q = add_q(&app, &c, &e, &[]).await;
    let (_, v) = act(&app, &c, &e, "publish").await;
    let token = v["token"].as_str().unwrap().to_owned();
    let (s, _) = send_multipart_as(
        &app,
        Method::PUT,
        &format!("/api/guru/questions/{}", q["id"].as_str().unwrap()),
        &c,
        &[
            ("text", "", b"Baru"),
            ("qtype", "", b"SINGLE"),
            ("option_text", "", b"A"),
            ("option_text", "", b"B"),
            ("correct", "", b"1"),
        ],
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    add_q(&app, &c, &e, &[]).await;
    let (_, v) = get_json(&app, &format!("/api/guru/exams/{e}"), &c).await;
    assert_eq!(
        (v["version"].as_i64(), v["token"].as_str()),
        (Some(3), Some(token.as_str()))
    );
    let content = open(&package(&pool, &e, 3).await, &token).unwrap();
    assert_eq!(content.questions.len(), 2);
    assert_eq!(content.questions[0].text, "Baru");
}

#[sqlx::test(migrations = "./migrations")]
async fn deletingLastQuestionOfPublishedExamRejected(pool: PgPool) {
    let (app, c, e) = setup(&pool).await;
    let q = add_q(&app, &c, &e, &[]).await;
    act(&app, &c, &e, "publish").await;
    let (s, v) = send_json(
        &app,
        Method::DELETE,
        &format!("/api/guru/questions/{}", q["id"].as_str().unwrap()),
        &c,
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(v["error"], "Ujian belum punya soal");
    let (n, ver): (i64, i32) =
        sqlx::query_as("SELECT (SELECT count(*) FROM questions), (SELECT version FROM exams)")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!((n, ver), (1, 1));
}

#[sqlx::test(migrations = "./migrations")]
async fn envelopeContainsNoCorrectFlags(pool: PgPool) {
    let (app, c, e) = setup(&pool).await;
    add_q(&app, &c, &e, &[]).await;
    let (_, v) = act(&app, &c, &e, "publish").await;
    let env = package(&pool, &e, 1).await;
    let content = open(&env, v["token"].as_str().unwrap()).unwrap();
    let plain = serde_json::to_string(&content).unwrap().to_lowercase();
    assert!(!plain.contains("correct"));
    let stored: Value = sqlx::query_scalar("SELECT envelope FROM exam_packages")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(!stored.to_string().to_lowercase().contains("correct"));
}

#[test]
fn tokenAlphabetExcludesAmbiguousChars() {
    for _ in 0..1000 {
        let t = generate_token();
        assert_eq!(t.len(), 12);
        assert!(!t.chars().any(|c| "0O1IL".contains(c)), "{t}");
        assert!(t
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()));
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn publishedContentCarriesShuffleFlags(pool: PgPool) {
    let (app, c, e) = setup(&pool).await;
    add_q(&app, &c, &e, &[]).await;
    let (_, v) = act(&app, &c, &e, "publish").await;
    let content = open(&package(&pool, &e, 1).await, v["token"].as_str().unwrap()).unwrap();
    assert!(content.shuffle_questions && content.shuffle_options);
}

#[sqlx::test(migrations = "./migrations")]
async fn pointsCarriedInEnvelope(pool: PgPool) {
    let (app, c, e) = setup(&pool).await;
    add_q(&app, &c, &e, &[("points", "", b"2.5")]).await;
    let (_, v) = act(&app, &c, &e, "publish").await;
    let content = open(&package(&pool, &e, 1).await, v["token"].as_str().unwrap()).unwrap();
    assert_eq!(content.questions[0].points, 2.5);
}

#[sqlx::test(migrations = "./migrations")]
async fn editingPublishedExamScheduleRepublishes(pool: PgPool) {
    let (app, c, e) = setup(&pool).await;
    add_q(&app, &c, &e, &[]).await;
    let (_, v) = act(&app, &c, &e, "publish").await;
    let token = v["token"].as_str().unwrap().to_owned();
    let (s, v) = send_json(
        &app,
        Method::PUT,
        &format!("/api/guru/exams/{e}"),
        &c,
        json!({"title":"UTS2","start":"2026-11-20T07:30","end":"2026-11-20T10:30"}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(
        (
            v["version"].as_i64(),
            v["status"].as_str(),
            v["token"].as_str()
        ),
        (Some(2), Some("PUBLISHED"), Some(token.as_str()))
    );
    let env = package(&pool, &e, 2).await;
    assert_eq!(env.end_at, v["endAt"].as_i64().unwrap());
    assert_eq!(env.title, "UTS2");
    assert!(!open(&env, &token).unwrap().shuffle_questions);
}

#[sqlx::test(migrations = "./migrations")]
async fn versionAlwaysMatchesLatestPackage(pool: PgPool) {
    let (app, c, e) = setup(&pool).await;
    let q = add_q(&app, &c, &e, &[]).await;
    act(&app, &c, &e, "publish").await;
    act(&app, &c, &e, "regenerate-token").await;
    add_q(&app, &c, &e, &[]).await;
    send_json(
        &app,
        Method::DELETE,
        &format!("/api/guru/questions/{}", q["id"].as_str().unwrap()),
        &c,
        json!({}),
    )
    .await;
    act(&app, &c, &e, "unpublish").await;
    act(&app, &c, &e, "publish").await;
    let (v, m): (i32, i32) = sqlx::query_as(
        "SELECT e.version, (SELECT max(version) FROM exam_packages p WHERE p.exam_id=e.id) FROM exams e",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((v, m), (5, 5));
}

async fn act_with(
    app: &axum::Router,
    c: &str,
    e: &str,
    what: &str,
    body: Value,
) -> (StatusCode, Value) {
    send_json(
        app,
        Method::POST,
        &format!("/api/guru/exams/{e}/{what}"),
        c,
        body,
    )
    .await
}

#[sqlx::test(migrations = "./migrations")]
async fn customTokenAcceptedAndOpensEnvelope(pool: PgPool) {
    let (app, c, e) = setup(&pool).await;
    add_q(&app, &c, &e, &[]).await;
    let (s, v) = act_with(&app, &c, &e, "publish", json!({"token": "  ujian-MAN3  "})).await;
    assert_eq!(
        (s, v["token"].as_str()),
        (StatusCode::OK, Some("ujian-MAN3"))
    );
    assert!(open(&package(&pool, &e, 1).await, "ujian-MAN3").is_ok());
    let (s, v) = act_with(
        &app,
        &c,
        &e,
        "regenerate-token",
        json!({"token": "Rahasia99"}),
    )
    .await;
    assert_eq!(
        (s, v["token"].as_str(), v["version"].as_i64()),
        (StatusCode::OK, Some("Rahasia99"), Some(2))
    );
    let env = package(&pool, &e, 2).await;
    assert!(open(&env, "Rahasia99").is_ok());
    assert!(open(&env, "rahasia99").is_err());
    let (_, v) = act_with(&app, &c, &e, "regenerate-token", json!({"token": "  "})).await;
    assert_eq!(v["token"].as_str().unwrap().len(), 12);
}

#[sqlx::test(migrations = "./migrations")]
async fn customTokenOutOfRangeRejected422(pool: PgPool) {
    let (app, c, e) = setup(&pool).await;
    add_q(&app, &c, &e, &[]).await;
    let long = "A".repeat(33);
    for t in [
        "abc12",
        "has space1",
        long.as_str(),
        "tab\there1",
        "kunci\u{e9}123",
    ] {
        let (s, v) = act_with(&app, &c, &e, "publish", json!({ "token": t })).await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{t}");
        assert_eq!(v["error"], "Token harus 6 sampai 32 karakter tanpa spasi");
    }
    let (_, v) = get_json(&app, &format!("/api/guru/exams/{e}"), &c).await;
    assert_eq!(v["status"], "DRAFT");
}
