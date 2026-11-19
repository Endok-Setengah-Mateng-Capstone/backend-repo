mod common;
use axum::http::StatusCode;
use sqlx::PgPool;

#[sqlx::test(migrations = "./migrations")]
async fn health_ok_and_schema_present(pool: PgPool) {
    let app = common::app(pool.clone()).await;
    let (st, body) = common::get_json(&app, "/health", "").await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(body, "ok");

    for t in [
        "users",
        "sessions",
        "students",
        "exams",
        "questions",
        "options",
        "exam_packages",
        "violations",
        "answers",
        "submissions",
        "exam_readiness",
        "exam_presence",
        "device_bindings",
        "device_alerts",
    ] {
        let n: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM information_schema.tables WHERE table_schema='public' AND table_name=$1",
        )
        .bind(t)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(n, 1, "missing table {t}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn login_as_creates_session_row(pool: PgPool) {
    let app = common::app(pool.clone()).await;
    let c = common::login_as(&app, &pool, "GURU").await;
    let sid = c.strip_prefix("session=").unwrap();
    let n: i64 =
        sqlx::query_scalar("SELECT count(*) FROM sessions WHERE id=$1 AND expires_at > now()")
            .bind(backend::guru::auth::session_key(sid))
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(n, 1);
}
