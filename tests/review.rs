mod common;
use axum::{
    body::Body,
    http::{header, Request, StatusCode},
};
use http_body_util::BodyExt;
use sqlx::PgPool;
use tower::ServiceExt;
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

/// `mins` = minutes after 2026-11-20 00:00 UTC.
async fn viol(pool: &PgPool, ex: Uuid, nisn: &str, cat: &str, mins: i32, dur: i64) {
    sqlx::query("INSERT INTO violations (id, exam_id, nisn, category, started_at, duration_ms, question_no) VALUES (gen_random_uuid(),$1,$2,$3,'2026-11-20T00:00:00Z'::timestamptz + make_interval(mins => $4),$5,3)")
        .bind(ex).bind(nisn).bind(cat).bind(mins).bind(dur)
        .execute(pool).await.unwrap();
}

async fn raw_get(app: &axum::Router, path: &str, cookie: &str) -> (axum::http::HeaderMap, Vec<u8>) {
    let res = app
        .clone()
        .oneshot(
            Request::get(path)
                .header(header::COOKIE, cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let h = res.headers().clone();
    (
        h,
        res.into_body().collect().await.unwrap().to_bytes().to_vec(),
    )
}

#[sqlx::test(migrations = "./migrations")]
async fn filters_by_category_and_nisn(pool: PgPool) {
    let app = common::app(pool.clone()).await;
    let c = common::login_as(&app, &pool, "GURU").await;
    let ex = exam(&pool).await;
    student(&pool, "1", "Ani").await;
    student(&pool, "2", "Budi").await;
    viol(&pool, ex, "1", "APP_EXIT", 1, 0).await;
    viol(&pool, ex, "1", "SPLIT_SCREEN", 2, 0).await;
    viol(&pool, ex, "2", "APP_EXIT", 3, 0).await;
    let (st, b) = common::get_json(
        &app,
        &format!("/api/guru/exams/{ex}/review?nisn=1&category=APP_EXIT"),
        &c,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(b.as_array().unwrap().len(), 1);
    assert_eq!(b[0]["name"], "Ani");
    assert_eq!(b[0]["className"], "XII");
    assert_eq!(b[0]["isViolation"], true);
    assert_eq!(b[0]["questionNo"], 3);
    let (_, b) = common::get_json(&app, &format!("/api/guru/exams/{ex}/review"), &c).await;
    assert_eq!(b.as_array().unwrap().len(), 3);
    assert_eq!(b[0]["nisn"], "2"); // newest first
}

#[sqlx::test(migrations = "./migrations")]
async fn info_events_hidden_when_only_violations(pool: PgPool) {
    let app = common::app(pool.clone()).await;
    let c = common::login_as(&app, &pool, "GURU").await;
    let ex = exam(&pool).await;
    student(&pool, "1", "Ani").await;
    viol(&pool, ex, "1", "ROTATION", 1, 0).await;
    viol(&pool, ex, "1", "COPY_PASTE", 2, 0).await;
    let (_, b) = common::get_json(
        &app,
        &format!("/api/guru/exams/{ex}/review?onlyViolations=1"),
        &c,
    )
    .await;
    assert_eq!(b.as_array().unwrap().len(), 1);
    assert_eq!(b[0]["category"], "COPY_PASTE");
}

#[sqlx::test(migrations = "./migrations")]
async fn script_name_returned_as_plain_json_string(pool: PgPool) {
    let app = common::app(pool.clone()).await;
    let c = common::login_as(&app, &pool, "GURU").await;
    let ex = exam(&pool).await;
    student(&pool, "1", "<script>alert(1)</script>").await;
    viol(&pool, ex, "1", "APP_EXIT", 1, 0).await;
    let (h, body) = raw_get(&app, &format!("/api/guru/exams/{ex}/review"), &c).await;
    assert!(h[header::CONTENT_TYPE]
        .to_str()
        .unwrap()
        .starts_with("application/json"));
    let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(v[0]["name"], "<script>alert(1)</script>");
}

#[sqlx::test(migrations = "./migrations")]
async fn csv_export_prefixes_formula_cells(pool: PgPool) {
    let app = common::app(pool.clone()).await;
    let c = common::login_as(&app, &pool, "GURU").await;
    let ex = exam(&pool).await;
    for (n, name) in [
        ("1", "=CMD()"),
        ("2", "+1"),
        ("3", "-1"),
        ("4", "@x"),
        ("5", "\tTab"),
    ] {
        student(&pool, n, name).await;
        viol(&pool, ex, n, "APP_EXIT", 1, 0).await;
    }
    let (h, body) = raw_get(&app, &format!("/api/guru/exams/{ex}/review.csv"), &c).await;
    assert_eq!(h[header::CONTENT_TYPE], "text/csv; charset=utf-8");
    assert_eq!(
        h[header::CONTENT_DISPOSITION],
        format!("attachment; filename=\"review-{ex}.csv\"")
    );
    let s = String::from_utf8(body).unwrap();
    assert!(s.starts_with('\u{FEFF}'));
    assert!(s.contains("Waktu;NISN;Nama;Kelas"), "{s}");
    for cell in ["'=CMD()", "'+1", "'-1", "'@x", "'\tTab"] {
        assert!(s.contains(cell), "{cell} missing in {s}");
    }
    assert!(!s.contains(";=CMD()"));
    assert_eq!(backend::csv_export::safe_cell("ok"), "ok");
}

#[sqlx::test(migrations = "./migrations")]
async fn timeline_ordered_ascending_with_duration(pool: PgPool) {
    let app = common::app(pool.clone()).await;
    let c = common::login_as(&app, &pool, "GURU").await;
    let ex = exam(&pool).await;
    student(&pool, "1", "Ani").await;
    viol(&pool, ex, "1", "ROTATION", 5, 0).await;
    viol(&pool, ex, "1", "APP_EXIT", 1, 4200).await;
    viol(&pool, ex, "1", "APP_EXIT", 3, 100).await;
    let (st, b) = common::get_json(&app, &format!("/api/guru/exams/{ex}/review/1"), &c).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(b["counts"]["APP_EXIT"], 2);
    assert_eq!(b["counts"]["ROTATION"], 1);
    assert_eq!(b["timeline"][0]["durationMs"], 4200);
    assert_eq!(b["timeline"][2]["category"], "ROTATION");
    let (st, _) = common::get_json(&app, &format!("/api/guru/exams/{ex}/review/999"), &c).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "./migrations")]
async fn unknown_category_rows_still_listed(pool: PgPool) {
    let app = common::app(pool.clone()).await;
    let c = common::login_as(&app, &pool, "GURU").await;
    let ex = exam(&pool).await;
    student(&pool, "1", "Ani").await;
    viol(&pool, ex, "1", "FUTURE_THING", 1, 0).await;
    let (st, b) = common::get_json(&app, &format!("/api/guru/exams/{ex}/review"), &c).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(b[0]["isViolation"], false);
    let (_, b) = common::get_json(
        &app,
        &format!("/api/guru/exams/{ex}/review?onlyViolations=1"),
        &c,
    )
    .await;
    assert_eq!(b.as_array().unwrap().len(), 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn guru_only_and_unknown_exam(pool: PgPool) {
    let app = common::app(pool.clone()).await;
    let c = common::login_as(&app, &pool, "GURU").await;
    let p = format!("/api/guru/exams/{}/review", Uuid::new_v4());
    assert_eq!(
        common::get_json(&app, &p, "").await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        common::get_json(&app, &p, &c).await.0,
        StatusCode::NOT_FOUND
    );
}
