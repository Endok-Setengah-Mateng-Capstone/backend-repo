mod common;
use axum::http::{Method, StatusCode};
use backend::guru::auth::session_key;
use common::{api_json, app};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

const TOK: &str = "tok-pres";
const TOK2: &str = "tok-pres2";

struct Fx {
    exam: Uuid,
    draft: Uuid,
    q: Uuid,
    opt: Uuid,
}

async fn fx(pool: &PgPool) -> Fx {
    let uid = Uuid::new_v4();
    sqlx::query("INSERT INTO users (id, username, name, role, password_hash) VALUES ($1,'g','G','GURU','x')")
        .bind(uid)
        .execute(pool)
        .await
        .unwrap();
    for (n, t) in [("111", TOK), ("222", TOK2)] {
        sqlx::query("INSERT INTO students (nisn, name, class_name, password_hash) VALUES ($1,'S','XII-A','x')")
            .bind(n)
            .execute(pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO student_sessions (token_hash, nisn, expires_at) VALUES ($1,$2, now() + interval '1 day')")
            .bind(session_key(t))
            .bind(n)
            .execute(pool)
            .await
            .unwrap();
    }
    let (exam, draft) = (Uuid::new_v4(), Uuid::new_v4());
    for (e, st) in [(exam, "PUBLISHED"), (draft, "DRAFT")] {
        sqlx::query("INSERT INTO exams (id, title, start_at, end_at, status, version, created_by, class_name) VALUES ($1,'E', now() - interval '2 hours', now() + interval '1 hour',$2,1,$3,'XII-A')")
            .bind(e)
            .bind(st)
            .bind(uid)
            .execute(pool)
            .await
            .unwrap();
    }
    let (q, opt) = (Uuid::new_v4(), Uuid::new_v4());
    sqlx::query(
        "INSERT INTO questions (id, exam_id, no, text, qtype) VALUES ($1,$2,1,'q','MULTI')",
    )
    .bind(q)
    .bind(exam)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO options (id, question_id, ord, text) VALUES ($1,$2,0,'o')")
        .bind(opt)
        .bind(q)
        .execute(pool)
        .await
        .unwrap();
    Fx {
        exam,
        draft,
        q,
        opt,
    }
}

async fn post(app: &axum::Router, p: &str, tok: &str, b: Value) -> (StatusCode, Value) {
    api_json(app, Method::POST, p, tok, Some(b)).await
}

#[sqlx::test]
async fn ready_upserts_latest_version(pool: PgPool) {
    let f = fx(&pool).await;
    let app = app(pool.clone()).await;
    let p = format!("/exams/{}/ready", f.exam);
    assert_eq!(
        post(&app, &p, TOK, json!({"version":1})).await.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        post(&app, &p, TOK, json!({"version":2})).await.0,
        StatusCode::NO_CONTENT
    );
    let rows: Vec<(i32, String)> =
        sqlx::query_as("SELECT version, device_id FROM exam_readiness WHERE nisn='111'")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(rows, vec![(2, "dev-1".to_string())]);
    assert_eq!(
        post(&app, &p, TOK, json!({"version":-1})).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
}

#[sqlx::test]
async fn heartbeat_updates_last_seen_with_server_clock(pool: PgPool) {
    let f = fx(&pool).await;
    let app = app(pool.clone()).await;
    let p = format!("/exams/{}/heartbeat", f.exam);
    // Payload time fields are ignored; only the server clock counts.
    let (s, _) = post(
        &app,
        &p,
        TOK,
        json!({"answeredCount":3,"lastSeen":"2001-01-01T00:00:00Z"}),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let (c, recent): (i32, bool) = sqlx::query_as(
        "SELECT answered_count, last_seen > now() - interval '1 minute' FROM exam_presence WHERE nisn='111'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((c, recent), (3, true));
    assert_eq!(
        post(&app, &p, TOK, json!({"answeredCount":-1})).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
}

#[sqlx::test]
async fn heartbeat_returns_server_time(pool: PgPool) {
    let f = fx(&pool).await;
    let app = app(pool).await;
    let before = chrono::Utc::now().timestamp_millis();
    let (s, b) = post(
        &app,
        &format!("/exams/{}/heartbeat", f.exam),
        TOK,
        json!({"answeredCount":0}),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let t = b["serverNowMs"].as_i64().unwrap();
    assert!(t >= before && t <= chrono::Utc::now().timestamp_millis());
}

#[sqlx::test]
async fn sync_touches_presence(pool: PgPool) {
    let f = fx(&pool).await;
    let app = app(pool.clone()).await;
    let payload = json!({"examId":f.exam,"questionId":f.q,"selected":[f.opt],"answeredAt":chrono::Utc::now().timestamp_millis()});
    let item = json!({"id":Uuid::new_v4(),"kind":"ANSWER","payloadJson":payload.to_string()});
    let (s, _) = post(&app, "/sync", TOK, json!({"items":[item]})).await;
    assert_eq!(s, StatusCode::OK);
    let n: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM exam_presence WHERE nisn='111' AND last_seen > now() - interval '1 minute'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(n, 1);
    // A quarantined item from another device must not touch presence.
    let item = json!({"id":Uuid::new_v4(),"kind":"ANSWER","payloadJson":payload.to_string()});
    let (s, _) = common::api_dev(
        &app,
        Method::POST,
        "/sync",
        TOK,
        Some("dev-2"),
        Some(json!({"items":[item]})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    sqlx::query("UPDATE exam_presence SET last_seen = now() - interval '1 hour'")
        .execute(&pool)
        .await
        .unwrap();
    let item = json!({"id":Uuid::new_v4(),"kind":"ANSWER","payloadJson":payload.to_string()});
    common::api_dev(
        &app,
        Method::POST,
        "/sync",
        TOK,
        Some("dev-2"),
        Some(json!({"items":[item]})),
    )
    .await;
    let n: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM exam_presence WHERE last_seen > now() - interval '1 minute'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(n, 0);
}

async fn answer(app: &axum::Router, f: &Fx, tok: &str) {
    let payload = json!({"examId":f.exam,"questionId":f.q,"selected":[f.opt],"answeredAt":1_700_000_000_000i64});
    let item = json!({"id":Uuid::new_v4(),"kind":"ANSWER","payloadJson":payload.to_string()});
    assert_eq!(
        post(app, "/sync", tok, json!({"items":[item]})).await.0,
        StatusCode::OK
    );
}

#[sqlx::test]
async fn my_answers_only_own(pool: PgPool) {
    let f = fx(&pool).await;
    let app = app(pool).await;
    answer(&app, &f, TOK).await;
    let p = format!("/exams/{}/my-answers", f.exam);
    let (s, b) = api_json(&app, Method::GET, &p, TOK, None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        b["answers"],
        json!([{"questionId":f.q,"selected":[f.opt],"answeredAt":1_700_000_000_000i64}])
    );
    let (s, b) = api_json(&app, Method::GET, &p, TOK2, None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(b, json!({"answers":[],"submittedAt":null}));
}

#[sqlx::test]
async fn my_answers_includes_submitted_at(pool: PgPool) {
    let f = fx(&pool).await;
    let app = app(pool).await;
    let ms = chrono::Utc::now().timestamp_millis() - 60_000;
    let payload = json!({"examId":f.exam,"submittedAt":ms});
    let item = json!({"id":Uuid::new_v4(),"kind":"SUBMIT","payloadJson":payload.to_string()});
    post(&app, "/sync", TOK, json!({"items":[item]})).await;
    let (_, b) = api_json(
        &app,
        Method::GET,
        &format!("/exams/{}/my-answers", f.exam),
        TOK,
        None,
    )
    .await;
    assert_eq!(b["submittedAt"], json!(ms));
}

#[sqlx::test]
async fn heartbeat_for_ineligible_exam_404(pool: PgPool) {
    let f = fx(&pool).await;
    let app = app(pool.clone()).await;
    for e in [f.draft, Uuid::new_v4()] {
        let (s, _) = post(
            &app,
            &format!("/exams/{e}/heartbeat"),
            TOK,
            json!({"answeredCount":0}),
        )
        .await;
        assert_eq!(s, StatusCode::NOT_FOUND);
        let (s, _) = api_json(
            &app,
            Method::GET,
            &format!("/exams/{e}/my-answers"),
            TOK,
            None,
        )
        .await;
        assert_eq!(s, StatusCode::NOT_FOUND);
    }
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM exam_presence")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 0);
}
