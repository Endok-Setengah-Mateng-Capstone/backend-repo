mod common;
use axum::http::{Method, StatusCode};
use backend::guru::auth::session_key;
use common::{api_json, app};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

const TOK: &str = "tok-111";

/// Student 111 in class XII-A with a live session; returns a guru user id for exams.created_by.
async fn setup(pool: &PgPool) -> Uuid {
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
    uid
}

async fn exam(pool: &PgPool, by: Uuid, title: &str, status: &str, class: Option<&str>) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query("INSERT INTO exams (id, title, start_at, end_at, status, version, created_by, class_name) VALUES ($1,$2,to_timestamp(1000),to_timestamp(2000),$3,1,$4,$5)")
        .bind(id)
        .bind(title)
        .bind(status)
        .bind(by)
        .bind(class)
        .execute(pool)
        .await
        .unwrap();
    pkg(pool, id, 1).await;
    id
}

async fn pkg(pool: &PgPool, id: Uuid, version: i32) {
    sqlx::query("INSERT INTO exam_packages (exam_id, version, envelope) VALUES ($1,$2,$3)")
        .bind(id)
        .bind(version)
        .bind(json!({"v": version, "examId": id, "ct": "abc"}))
        .execute(pool)
        .await
        .unwrap();
}

async fn list(app: &axum::Router) -> Vec<Value> {
    let (s, v) = api_json(app, Method::GET, "/exams", TOK, None).await;
    assert_eq!(s, StatusCode::OK);
    v.as_array().unwrap().clone()
}

#[sqlx::test]
async fn lists_only_published_eligible_exams(pool: PgPool) {
    let by = setup(&pool).await;
    exam(&pool, by, "draft", "DRAFT", None).await;
    exam(&pool, by, "other", "PUBLISHED", Some("XII-B")).await;
    exam(&pool, by, "mine", "PUBLISHED", Some("XII-A")).await;
    exam(&pool, by, "all", "PUBLISHED", None).await;
    let app = app(pool).await;
    let mut titles: Vec<String> = list(&app)
        .await
        .iter()
        .map(|e| e["title"].as_str().unwrap().into())
        .collect();
    titles.sort();
    assert_eq!(titles, ["all", "mine"]);
}

#[sqlx::test]
async fn list_returns_latest_version(pool: PgPool) {
    let by = setup(&pool).await;
    let id = exam(&pool, by, "t", "PUBLISHED", None).await;
    sqlx::query("UPDATE exams SET version = 2 WHERE id = $1")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    pkg(&pool, id, 2).await;
    let app = app(pool).await;
    let l = list(&app).await;
    assert_eq!(l.len(), 1);
    assert_eq!(
        l[0],
        json!({"examId": id, "title": "t", "version": 2, "startAt": 1_000_000, "endAt": 2_000_000})
    );
}

#[sqlx::test]
async fn package_returns_latest_envelope(pool: PgPool) {
    let by = setup(&pool).await;
    let id = exam(&pool, by, "t", "PUBLISHED", None).await;
    pkg(&pool, id, 2).await;
    let app = app(pool).await;
    let (s, v) = api_json(
        &app,
        Method::GET,
        &format!("/exams/{id}/package"),
        TOK,
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v, json!({"v": 2, "examId": id, "ct": "abc"}));
}

#[sqlx::test]
async fn package_of_draft_is_404(pool: PgPool) {
    let by = setup(&pool).await;
    let id = exam(&pool, by, "t", "DRAFT", None).await;
    let app = app(pool).await;
    for p in [id.to_string(), Uuid::new_v4().to_string(), "bogus".into()] {
        let (s, v) = api_json(&app, Method::GET, &format!("/exams/{p}/package"), TOK, None).await;
        assert_eq!(s, StatusCode::NOT_FOUND, "{p}");
        assert!(v["error"].is_string());
    }
}

#[sqlx::test]
async fn package_of_other_class_is_404(pool: PgPool) {
    let by = setup(&pool).await;
    let id = exam(&pool, by, "t", "PUBLISHED", Some("XII-B")).await;
    let app = app(pool).await;
    let (s, _) = api_json(
        &app,
        Method::GET,
        &format!("/exams/{id}/package"),
        TOK,
        None,
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[sqlx::test]
async fn package_json_has_no_token_or_correct_keys(pool: PgPool) {
    let by = setup(&pool).await;
    let id = exam(&pool, by, "t", "DRAFT", None).await;
    sqlx::query("DELETE FROM exam_packages")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE exams SET version = 0, token = 'Rahasia99' WHERE id = $1")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    let q = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO questions (id, exam_id, no, text, qtype) VALUES ($1,$2,1,'Soal?','SINGLE')",
    )
    .bind(q)
    .bind(id)
    .execute(&pool)
    .await
    .unwrap();
    for (ord, correct) in [(0, true), (1, false)] {
        sqlx::query(
            "INSERT INTO options (id, question_id, ord, text, is_correct) VALUES ($1,$2,$3,'x',$4)",
        )
        .bind(Uuid::new_v4())
        .bind(q)
        .bind(ord)
        .bind(correct)
        .execute(&pool)
        .await
        .unwrap();
    }
    // Real sealed package via the publish path.
    backend::guru::publish::publish(&pool, id).await.unwrap();
    let app = app(pool).await;
    let (s, v) = api_json(
        &app,
        Method::GET,
        &format!("/exams/{id}/package"),
        TOK,
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let body = v.to_string().to_lowercase();
    for bad in ["token", "correct", "iscorrect", "rahasia99"] {
        assert!(!body.contains(bad), "leak: {bad}");
    }
    let body = serde_json::to_string(&list(&app).await)
        .unwrap()
        .to_lowercase();
    assert!(!body.contains("token") && !body.contains("correct"));
}

#[sqlx::test]
async fn unpublished_after_download_disappears_from_list(pool: PgPool) {
    let by = setup(&pool).await;
    let id = exam(&pool, by, "t", "PUBLISHED", None).await;
    let app = app(pool.clone()).await;
    assert_eq!(list(&app).await.len(), 1);
    let (s, _) = api_json(
        &app,
        Method::GET,
        &format!("/exams/{id}/package"),
        TOK,
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    sqlx::query("UPDATE exams SET status = 'DRAFT'")
        .execute(&pool)
        .await
        .unwrap();
    assert!(list(&app).await.is_empty());
}

#[sqlx::test]
async fn exam_routes_require_session(pool: PgPool) {
    let app = app(pool).await;
    for p in [
        "/exams",
        "/exams/00000000-0000-0000-0000-000000000000/package",
    ] {
        let (s, _) = api_json(&app, Method::GET, p, "", None).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED);
    }
}
