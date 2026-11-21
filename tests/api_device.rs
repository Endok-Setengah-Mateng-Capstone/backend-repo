mod common;
use axum::http::{Method, StatusCode};
use backend::guru::auth::session_key;
use common::{api_dev, app};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

const TOK: &str = "tok-dev";

struct Fx {
    exams: [Uuid; 2],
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
    sqlx::query("INSERT INTO students (nisn, name, class_name, password_hash) VALUES ('111','Budi','XII-A','x')")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO student_sessions (token_hash, nisn, expires_at) VALUES ($1,'111', now() + interval '1 day')")
        .bind(session_key(TOK))
        .execute(pool)
        .await
        .unwrap();
    let mut exams = [Uuid::new_v4(), Uuid::new_v4()];
    for e in &mut exams {
        sqlx::query("INSERT INTO exams (id, title, start_at, end_at, status, version, created_by, class_name) VALUES ($1,'E', now() - interval '2 hours', now() + interval '1 hour','PUBLISHED',1,$2,'XII-A')")
            .bind(*e)
            .bind(uid)
            .execute(pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO exam_packages (exam_id, version, envelope) VALUES ($1,1,$2)")
            .bind(*e)
            .bind(json!({"v": 1}))
            .execute(pool)
            .await
            .unwrap();
    }
    let (q, opt) = (Uuid::new_v4(), Uuid::new_v4());
    sqlx::query(
        "INSERT INTO questions (id, exam_id, no, text, qtype) VALUES ($1,$2,1,'q','MULTI')",
    )
    .bind(q)
    .bind(exams[0])
    .execute(pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO options (id, question_id, ord, text) VALUES ($1,$2,0,'o')")
        .bind(opt)
        .bind(q)
        .execute(pool)
        .await
        .unwrap();
    Fx { exams, q, opt }
}

async fn call(
    app: &axum::Router,
    m: Method,
    path: &str,
    dev: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    api_dev(app, m, path, TOK, Some(dev), body).await
}

async fn ready(app: &axum::Router, e: Uuid, dev: &str) -> (StatusCode, Value) {
    let p = format!("/exams/{e}/ready");
    call(app, Method::POST, &p, dev, Some(json!({"version":1}))).await
}

async fn heartbeat(app: &axum::Router, e: Uuid, dev: &str) -> (StatusCode, Value) {
    let p = format!("/exams/{e}/heartbeat");
    call(app, Method::POST, &p, dev, Some(json!({"answeredCount":0}))).await
}

async fn sync_answer(app: &axum::Router, f: &Fx, dev: &str) -> (StatusCode, Value, Uuid) {
    let id = Uuid::new_v4();
    let payload =
        json!({"examId":f.exams[0],"questionId":f.q,"selected":[f.opt],"answeredAt":1000});
    let item = json!({"id":id,"kind":"ANSWER","payloadJson":payload.to_string()});
    let (s, v) = call(
        app,
        Method::POST,
        "/sync",
        dev,
        Some(json!({"items":[item]})),
    )
    .await;
    (s, v, id)
}

async fn count(pool: &PgPool, t: &str) -> i64 {
    sqlx::query_scalar(&format!("SELECT count(*) FROM {t}"))
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn bound(pool: &PgPool, e: Uuid) -> Option<String> {
    sqlx::query_scalar("SELECT device_id FROM device_bindings WHERE exam_id=$1")
        .bind(e)
        .fetch_optional(pool)
        .await
        .unwrap()
}

fn mismatch() -> (StatusCode, Value) {
    (StatusCode::CONFLICT, json!({"error":"DEVICE_MISMATCH"}))
}

#[sqlx::test]
async fn first_device_binds_on_ready(pool: PgPool) {
    let f = fx(&pool).await;
    let app = app(pool.clone()).await;
    assert_eq!(
        ready(&app, f.exams[0], "dev-a").await.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(bound(&pool, f.exams[0]).await.as_deref(), Some("dev-a"));
}

#[sqlx::test]
async fn package_download_checks_but_never_binds(pool: PgPool) {
    let f = fx(&pool).await;
    let app = app(pool.clone()).await;
    let p = format!("/exams/{}/package", f.exams[0]);
    assert_eq!(
        call(&app, Method::GET, &p, "dev-a", None).await.0,
        StatusCode::OK
    );
    assert_eq!(count(&pool, "device_bindings").await, 0);
    ready(&app, f.exams[0], "dev-a").await;
    assert_eq!(call(&app, Method::GET, &p, "dev-b", None).await, mismatch());
    assert_eq!(
        call(&app, Method::GET, &p, "dev-a", None).await.0,
        StatusCode::OK
    );
}

#[sqlx::test]
async fn second_device_gets_409_on_heartbeat(pool: PgPool) {
    let f = fx(&pool).await;
    let app = app(pool.clone()).await;
    assert_eq!(heartbeat(&app, f.exams[0], "dev-a").await.0, StatusCode::OK);
    assert_eq!(heartbeat(&app, f.exams[0], "dev-b").await, mismatch());
}

#[sqlx::test]
async fn second_device_sync_items_quarantined_not_applied(pool: PgPool) {
    let f = fx(&pool).await;
    let app = app(pool.clone()).await;
    assert_eq!(sync_answer(&app, &f, "dev-a").await.0, StatusCode::OK);
    assert_eq!(count(&pool, "answers").await, 1);
    sqlx::query("DELETE FROM answers")
        .execute(&pool)
        .await
        .unwrap();
    let (s, v, id) = sync_answer(&app, &f, "dev-b").await;
    assert_eq!((s, v), (StatusCode::OK, json!({"acceptedIds":[id]})));
    assert_eq!(count(&pool, "answers").await, 0);
    let (reason, payload): (String, String) =
        sqlx::query_as("SELECT reason, payload FROM rejected_items WHERE id=$1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(reason, "DEVICE_MISMATCH");
    assert!(payload.contains(&f.q.to_string()));
}

#[sqlx::test]
async fn same_device_repeat_ok(pool: PgPool) {
    let f = fx(&pool).await;
    let app = app(pool.clone()).await;
    for _ in 0..2 {
        assert_eq!(
            ready(&app, f.exams[0], "dev-a").await.0,
            StatusCode::NO_CONTENT
        );
        assert_eq!(heartbeat(&app, f.exams[0], "dev-a").await.0, StatusCode::OK);
    }
    assert_eq!(count(&pool, "device_bindings").await, 1);
    assert_eq!(count(&pool, "device_alerts").await, 0);
}

#[sqlx::test]
async fn reset_then_new_device_binds(pool: PgPool) {
    let f = fx(&pool).await;
    let app = app(pool.clone()).await;
    ready(&app, f.exams[0], "dev-a").await;
    assert_eq!(heartbeat(&app, f.exams[0], "dev-b").await, mismatch());
    sqlx::query("DELETE FROM device_bindings")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(heartbeat(&app, f.exams[0], "dev-b").await.0, StatusCode::OK);
    assert_eq!(bound(&pool, f.exams[0]).await.as_deref(), Some("dev-b"));
}

#[sqlx::test]
async fn alert_inserted_once(pool: PgPool) {
    let f = fx(&pool).await;
    let app = app(pool.clone()).await;
    ready(&app, f.exams[0], "dev-a").await;
    heartbeat(&app, f.exams[0], "dev-b").await;
    heartbeat(&app, f.exams[0], "dev-b").await;
    sync_answer(&app, &f, "dev-b").await;
    assert_eq!(count(&pool, "device_alerts").await, 1);
    heartbeat(&app, f.exams[0], "dev-c").await;
    assert_eq!(count(&pool, "device_alerts").await, 2);
}

#[sqlx::test]
async fn missing_header400(pool: PgPool) {
    let f = fx(&pool).await;
    let app = app(pool.clone()).await;
    let pkg = format!("/exams/{}/package", f.exams[0]);
    let hb = format!("/exams/{}/heartbeat", f.exams[0]);
    for (m, p, b) in [
        (Method::GET, pkg.as_str(), None),
        (Method::POST, "/sync", Some(json!({"items":[]}))),
        (Method::POST, hb.as_str(), Some(json!({"answeredCount":0}))),
    ] {
        let (s, v) = api_dev(&app, m, p, TOK, None, b).await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
        assert!(v["error"].is_string());
    }
    let long = "a".repeat(65);
    for bad in [long.as_str(), "a b", "a/b", ""] {
        let (s, _) = api_dev(&app, Method::GET, &pkg, TOK, Some(bad), None).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{bad:?}");
    }
    // the exam list is not exam-scoped
    let (s, _) = api_dev(&app, Method::GET, "/exams", TOK, None, None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(count(&pool, "device_bindings").await, 0);
}

#[sqlx::test]
async fn binding_is_per_exam(pool: PgPool) {
    let f = fx(&pool).await;
    let app = app(pool.clone()).await;
    assert_eq!(heartbeat(&app, f.exams[0], "dev-a").await.0, StatusCode::OK);
    assert_eq!(heartbeat(&app, f.exams[1], "dev-b").await.0, StatusCode::OK);
    assert_eq!(heartbeat(&app, f.exams[0], "dev-b").await, mismatch());
}

#[sqlx::test]
async fn ineligible_exam_sync_does_not_bind(pool: PgPool) {
    let f = fx(&pool).await;
    let app = app(pool.clone()).await;
    sqlx::query("UPDATE exams SET status='DRAFT'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(sync_answer(&app, &f, "dev-a").await.0, StatusCode::OK);
    assert_eq!(count(&pool, "device_bindings").await, 0);
    sqlx::query("UPDATE exams SET status='PUBLISHED'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(heartbeat(&app, f.exams[0], "dev-b").await.0, StatusCode::OK);
    assert_eq!(bound(&pool, f.exams[0]).await.as_deref(), Some("dev-b"));
}

#[sqlx::test]
async fn quarantined_item_replay_stays_rejected_after_reset(pool: PgPool) {
    let f = fx(&pool).await;
    let app = app(pool.clone()).await;
    ready(&app, f.exams[0], "dev-a").await;
    let payload =
        json!({"examId":f.exams[0],"questionId":f.q,"selected":[f.opt],"answeredAt":1000});
    let id = Uuid::new_v4();
    let body = json!({"items":[{"id":id,"kind":"ANSWER","payloadJson":payload.to_string()}]});
    call(&app, Method::POST, "/sync", "dev-b", Some(body.clone())).await;
    assert_eq!(count(&pool, "rejected_items").await, 1);
    sqlx::query("DELETE FROM device_bindings")
        .execute(&pool)
        .await
        .unwrap();
    let (s, v) = call(&app, Method::POST, "/sync", "dev-b", Some(body)).await;
    assert_eq!((s, v), (StatusCode::OK, json!({"acceptedIds":[id]})));
    assert_eq!(count(&pool, "answers").await, 0);
    assert_eq!(count(&pool, "rejected_items").await, 1);
}

#[sqlx::test]
async fn concurrent_ready_from_two_devices_binds_exactly_one(pool: PgPool) {
    let f = fx(&pool).await;
    let app = app(pool.clone()).await;
    let (a, b) = tokio::join!(
        ready(&app, f.exams[0], "dev-a"),
        ready(&app, f.exams[0], "dev-b")
    );
    let mut s = [a.0, b.0];
    s.sort();
    assert_eq!(s, [StatusCode::NO_CONTENT, StatusCode::CONFLICT]);
}
