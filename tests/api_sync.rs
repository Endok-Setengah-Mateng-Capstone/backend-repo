mod common;
use axum::http::{Method, StatusCode};
use backend::guru::auth::session_key;
use common::{api_json, app};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

const TOK: &str = "tok-sync";

struct Fx {
    exam: Uuid,
    q: Uuid,
    opts: [Uuid; 2],
    end_ms: i64,
}

async fn student(pool: &PgPool, nisn: &str) {
    sqlx::query(
        "INSERT INTO students (nisn, name, class_name, password_hash) VALUES ($1,'S','XII-A','x')",
    )
    .bind(nisn)
    .execute(pool)
    .await
    .unwrap();
}

async fn session(pool: &PgPool, nisn: &str, tok: &str) {
    sqlx::query("INSERT INTO student_sessions (token_hash, nisn, expires_at) VALUES ($1,$2, now() + interval '1 day')")
        .bind(session_key(tok))
        .bind(nisn)
        .execute(pool)
        .await
        .unwrap();
}

async fn question(pool: &PgPool, exam: Uuid, no: i32) -> (Uuid, [Uuid; 2]) {
    let q = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO questions (id, exam_id, no, text, qtype) VALUES ($1,$2,$3,'q','MULTI')",
    )
    .bind(q)
    .bind(exam)
    .bind(no)
    .execute(pool)
    .await
    .unwrap();
    let opts = [Uuid::new_v4(), Uuid::new_v4()];
    for (i, o) in opts.iter().enumerate() {
        sqlx::query("INSERT INTO options (id, question_id, ord, text) VALUES ($1,$2,$3,'o')")
            .bind(o)
            .bind(q)
            .bind(i as i32)
            .execute(pool)
            .await
            .unwrap();
    }
    (q, opts)
}

async fn exam(pool: &PgPool) -> Uuid {
    let uid = Uuid::new_v4();
    sqlx::query("INSERT INTO users (id, username, name, role, password_hash) VALUES ($1,'g','G','GURU','x') ON CONFLICT DO NOTHING")
        .bind(uid)
        .execute(pool)
        .await
        .unwrap();
    let uid: Uuid = sqlx::query_scalar("SELECT id FROM users WHERE username='g'")
        .fetch_one(pool)
        .await
        .unwrap();
    let e = Uuid::new_v4();
    sqlx::query("INSERT INTO exams (id, title, start_at, end_at, status, created_by, class_name) VALUES ($1,'E', now() - interval '2 hours', now() - interval '1 hour','PUBLISHED',$2,'XII-A')")
        .bind(e)
        .bind(uid)
        .execute(pool)
        .await
        .unwrap();
    e
}

async fn fx(pool: &PgPool) -> Fx {
    student(pool, "111").await;
    session(pool, "111", TOK).await;
    let exam = exam(pool).await;
    let (q, opts) = question(pool, exam, 1).await;
    let end_ms: i64 = sqlx::query_scalar(
        "SELECT (extract(epoch from end_at)*1000)::bigint FROM exams WHERE id=$1",
    )
    .bind(exam)
    .fetch_one(pool)
    .await
    .unwrap();
    Fx {
        exam,
        q,
        opts,
        end_ms,
    }
}

fn answer(id: Uuid, exam: Uuid, q: Uuid, sel: &[Uuid], at: i64) -> Value {
    let payload = json!({"examId":exam,"questionId":q,"selected":sel,"answeredAt":at});
    json!({"id":id,"kind":"ANSWER","payloadJson":payload.to_string()})
}

async fn sync(app: &axum::Router, items: Vec<Value>) -> (StatusCode, Value) {
    api_json(
        app,
        Method::POST,
        "/sync",
        TOK,
        Some(json!({"items":items})),
    )
    .await
}

async fn rows(pool: &PgPool, t: &str) -> i64 {
    sqlx::query_scalar(&format!("SELECT count(*) FROM {t}"))
        .fetch_one(pool)
        .await
        .unwrap()
}

#[sqlx::test]
async fn answer_applied_and_acknowledged(pool: PgPool) {
    let f = fx(&pool).await;
    let app = app(pool.clone()).await;
    let id = Uuid::new_v4();
    let (s, v) = sync(
        &app,
        vec![answer(
            id,
            f.exam,
            f.q,
            &[f.opts[1], f.opts[0]],
            f.end_ms - 1000,
        )],
    )
    .await;
    assert_eq!((s, v), (StatusCode::OK, json!({"acceptedIds":[id]})));
    let (sel, late): (String, bool) =
        sqlx::query_as("SELECT selected, late FROM answers WHERE nisn='111'")
            .fetch_one(&pool)
            .await
            .unwrap();
    let mut o = f.opts;
    o.sort();
    assert_eq!(sel, format!("{},{}", o[0], o[1]));
    assert!(!late);
}

#[sqlx::test]
async fn same_batch_twice_keeps_one_row_and_acknowledges_both(pool: PgPool) {
    let f = fx(&pool).await;
    let app = app(pool.clone()).await;
    let id = Uuid::new_v4();
    let items = vec![answer(id, f.exam, f.q, &[f.opts[0]], f.end_ms - 1000)];
    let a = sync(&app, items.clone()).await;
    let b = sync(&app, items).await;
    assert_eq!(a, b);
    assert_eq!(b.1, json!({"acceptedIds":[id]}));
    assert_eq!(
        (
            rows(&pool, "answers").await,
            rows(&pool, "processed_items").await
        ),
        (1, 1)
    );
}

#[sqlx::test]
async fn older_answered_at_does_not_overwrite_newer(pool: PgPool) {
    let f = fx(&pool).await;
    let app = app(pool.clone()).await;
    sync(
        &app,
        vec![answer(
            Uuid::new_v4(),
            f.exam,
            f.q,
            &[f.opts[0]],
            f.end_ms - 1000,
        )],
    )
    .await;
    sync(
        &app,
        vec![answer(
            Uuid::new_v4(),
            f.exam,
            f.q,
            &[f.opts[1]],
            f.end_ms - 5000,
        )],
    )
    .await;
    let sel: String = sqlx::query_scalar("SELECT selected FROM answers")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(sel, f.opts[0].to_string());
    assert_eq!(rows(&pool, "rejected_items").await, 0);
}

#[sqlx::test]
async fn empty_selection_stored_as_empty_string(pool: PgPool) {
    let f = fx(&pool).await;
    let app = app(pool.clone()).await;
    sync(
        &app,
        vec![answer(Uuid::new_v4(), f.exam, f.q, &[], f.end_ms - 1000)],
    )
    .await;
    let sel: String = sqlx::query_scalar("SELECT selected FROM answers")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(sel, "");
}

#[sqlx::test]
async fn late_answer_flagged(pool: PgPool) {
    let f = fx(&pool).await;
    let app = app(pool.clone()).await;
    sync(
        &app,
        vec![answer(
            Uuid::new_v4(),
            f.exam,
            f.q,
            &[f.opts[0]],
            f.end_ms + 3 * 60_000,
        )],
    )
    .await;
    let late: bool = sqlx::query_scalar("SELECT late FROM answers")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(late);
}

#[sqlx::test]
async fn question_from_other_exam_quarantined(pool: PgPool) {
    let f = fx(&pool).await;
    let other = exam(&pool).await;
    let (oq, _) = question(&pool, other, 1).await;
    let app = app(pool.clone()).await;
    let id = Uuid::new_v4();
    let (s, v) = sync(&app, vec![answer(id, f.exam, oq, &[], f.end_ms - 1000)]).await;
    assert_eq!((s, v), (StatusCode::OK, json!({"acceptedIds":[id]})));
    assert_eq!(
        (
            rows(&pool, "answers").await,
            rows(&pool, "rejected_items").await
        ),
        (0, 1)
    );
}

#[sqlx::test]
async fn payload_nisn_ignored_session_nisn_used(pool: PgPool) {
    let f = fx(&pool).await;
    student(&pool, "222").await;
    let app = app(pool.clone()).await;
    let payload = json!({"nisn":"222","examId":f.exam,"questionId":f.q,"selected":[f.opts[0]],"answeredAt":f.end_ms-1000});
    let item = json!({"id":Uuid::new_v4(),"kind":"ANSWER","payloadJson":payload.to_string()});
    sync(&app, vec![item]).await;
    let nisn: Vec<String> = sqlx::query_scalar("SELECT nisn FROM answers")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(nisn, vec!["111"]);
}

#[sqlx::test]
async fn unknown_option_id_quarantined(pool: PgPool) {
    let f = fx(&pool).await;
    let app = app(pool.clone()).await;
    let (s, _) = sync(
        &app,
        vec![answer(
            Uuid::new_v4(),
            f.exam,
            f.q,
            &[f.opts[0], Uuid::new_v4()],
            f.end_ms - 1000,
        )],
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        (
            rows(&pool, "answers").await,
            rows(&pool, "rejected_items").await
        ),
        (0, 1)
    );
}

#[sqlx::test]
async fn replay_of_quarantined_stays_rejected(pool: PgPool) {
    let f = fx(&pool).await;
    sqlx::query("UPDATE exams SET status='DRAFT'")
        .execute(&pool)
        .await
        .unwrap();
    let app = app(pool.clone()).await;
    let items = vec![answer(
        Uuid::new_v4(),
        f.exam,
        f.q,
        &[f.opts[0]],
        f.end_ms - 1000,
    )];
    sync(&app, items.clone()).await;
    sqlx::query("UPDATE exams SET status='PUBLISHED'")
        .execute(&pool)
        .await
        .unwrap();
    let (s, v) = sync(&app, items.clone()).await;
    assert_eq!(
        (s, v),
        (StatusCode::OK, json!({"acceptedIds":[items[0]["id"]]}))
    );
    assert_eq!(
        (
            rows(&pool, "rejected_items").await,
            rows(&pool, "answers").await
        ),
        (1, 0)
    );
}

#[sqlx::test]
async fn future_answered_at_is_clamped_and_can_be_overwritten(pool: PgPool) {
    let f = fx(&pool).await;
    let app = app(pool.clone()).await;
    let far = f.end_ms + 10 * 24 * 3600 * 1000;
    sync(
        &app,
        vec![answer(Uuid::new_v4(), f.exam, f.q, &[f.opts[0]], far)],
    )
    .await;
    let (stored, late): (i64, bool) =
        sqlx::query_as("SELECT (extract(epoch from answered_at)*1000)::bigint, late FROM answers")
            .fetch_one(&pool)
            .await
            .unwrap();
    let now: i64 = sqlx::query_scalar("SELECT (extract(epoch from now())*1000)::bigint")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(stored <= now && stored > now - 60_000, "clamped to now");
    assert!(late, "clamped to now, which is after the exam end");
    // A later-but-sane answer (now - 1s) must beat the clamped one only if newer; use now.
    let (s, _) = sync(
        &app,
        vec![answer(
            Uuid::new_v4(),
            f.exam,
            f.q,
            &[f.opts[1]],
            now + 1_000,
        )],
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let sel: String = sqlx::query_scalar("SELECT selected FROM answers")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(sel, f.opts[1].to_string());
}

#[sqlx::test]
async fn ineligible_exam_and_bad_payload_quarantined(pool: PgPool) {
    let f = fx(&pool).await;
    let draft = exam(&pool).await;
    sqlx::query("UPDATE exams SET status='DRAFT' WHERE id=$1")
        .bind(draft)
        .execute(&pool)
        .await
        .unwrap();
    let (dq, dopts) = question(&pool, draft, 1).await;
    let other = exam(&pool).await;
    sqlx::query("UPDATE exams SET class_name='XII-B' WHERE id=$1")
        .bind(other)
        .execute(&pool)
        .await
        .unwrap();
    let (oq, oopts) = question(&pool, other, 1).await;
    let app = app(pool.clone()).await;
    let ids: Vec<Uuid> = (0..3).map(|_| Uuid::new_v4()).collect();
    let items = vec![
        answer(ids[0], draft, dq, &[dopts[0]], f.end_ms - 1000),
        answer(ids[1], other, oq, &[oopts[0]], f.end_ms - 1000),
        json!({"id":ids[2],"kind":"ANSWER","payloadJson":"not json"}),
    ];
    let (s, v) = sync(&app, items).await;
    assert_eq!((s, v), (StatusCode::OK, json!({"acceptedIds":ids})));
    assert_eq!(
        (
            rows(&pool, "answers").await,
            rows(&pool, "rejected_items").await
        ),
        (0, 3)
    );
}

fn violation(id: Uuid, exam: Uuid, cat: &str, dur: i64) -> Value {
    let payload = json!({"examId":exam,"category":cat,"startedAt":1_700_000_000_000i64,"durationMs":dur,"questionNo":3});
    json!({"id":id,"kind":"VIOLATION","payloadJson":payload.to_string()})
}

fn submit(id: Uuid, exam: Uuid, at: i64) -> Value {
    let payload = json!({"examId":exam,"submittedAt":at});
    json!({"id":id,"kind":"SUBMIT","payloadJson":payload.to_string()})
}

#[sqlx::test]
async fn violation_inserted_with_item_id_as_pk(pool: PgPool) {
    let f = fx(&pool).await;
    let app = app(pool.clone()).await;
    let id = Uuid::new_v4();
    let (s, v) = sync(&app, vec![violation(id, f.exam, "APP_EXIT", 1500)]).await;
    assert_eq!((s, v), (StatusCode::OK, json!({"acceptedIds":[id]})));
    let (pk, nisn, cat, dur, qn): (Uuid, String, String, i64, i32) =
        sqlx::query_as("SELECT id, nisn, category, duration_ms, question_no FROM violations")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        (pk, nisn.as_str(), cat.as_str(), dur, qn),
        (id, "111", "APP_EXIT", 1500, 3)
    );
}

#[sqlx::test]
async fn bad_category_quarantined_and_acknowledged(pool: PgPool) {
    let f = fx(&pool).await;
    let app = app(pool.clone()).await;
    let id = Uuid::new_v4();
    let (s, v) = sync(&app, vec![violation(id, f.exam, "drop table", 0)]).await;
    assert_eq!((s, v), (StatusCode::OK, json!({"acceptedIds":[id]})));
    assert_eq!(
        (
            rows(&pool, "violations").await,
            rows(&pool, "rejected_items").await
        ),
        (0, 1)
    );
}

#[sqlx::test]
async fn negative_duration_quarantined(pool: PgPool) {
    let f = fx(&pool).await;
    let app = app(pool.clone()).await;
    sync(
        &app,
        vec![violation(Uuid::new_v4(), f.exam, "APP_EXIT", -1)],
    )
    .await;
    assert_eq!(
        (
            rows(&pool, "violations").await,
            rows(&pool, "rejected_items").await
        ),
        (0, 1)
    );
}

#[sqlx::test]
async fn one_bad_item_among_50_others_applied(pool: PgPool) {
    let f = fx(&pool).await;
    let app = app(pool.clone()).await;
    let ids: Vec<Uuid> = (0..50).map(|_| Uuid::new_v4()).collect();
    let items = ids
        .iter()
        .enumerate()
        .map(|(i, id)| violation(*id, f.exam, if i == 20 { "bad cat" } else { "APP_EXIT" }, 0))
        .collect();
    let (s, v) = sync(&app, items).await;
    assert_eq!((s, v), (StatusCode::OK, json!({"acceptedIds":ids})));
    assert_eq!(
        (
            rows(&pool, "violations").await,
            rows(&pool, "rejected_items").await
        ),
        (49, 1)
    );
}

#[sqlx::test]
async fn submit_keeps_earliest(pool: PgPool) {
    let f = fx(&pool).await;
    let app = app(pool.clone()).await;
    let t = f.end_ms - 60_000;
    for at in [t, t - 5000, t + 5000] {
        sync(&app, vec![submit(Uuid::new_v4(), f.exam, at)]).await;
    }
    let got: Vec<i64> = sqlx::query_scalar(
        "SELECT (extract(epoch from submitted_at)*1000)::bigint FROM submissions",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(got, vec![t - 5000]);
}

#[sqlx::test]
async fn unknown_kind_quarantined(pool: PgPool) {
    fx(&pool).await;
    let app = app(pool.clone()).await;
    let id = Uuid::new_v4();
    let (s, v) = sync(
        &app,
        vec![json!({"id":id,"kind":"WHAT","payloadJson":"{}"})],
    )
    .await;
    assert_eq!((s, v), (StatusCode::OK, json!({"acceptedIds":[id]})));
    assert_eq!(rows(&pool, "rejected_items").await, 1);
}

#[sqlx::test]
async fn items_201_rejected_413(pool: PgPool) {
    let f = fx(&pool).await;
    let app = app(pool.clone()).await;
    let items = (0..201)
        .map(|_| violation(Uuid::new_v4(), f.exam, "APP_EXIT", 0))
        .collect();
    let (s, v) = sync(&app, items).await;
    assert_eq!(s, StatusCode::PAYLOAD_TOO_LARGE);
    assert!(v["error"].is_string());
    assert_eq!(rows(&pool, "violations").await, 0);
}

#[sqlx::test]
async fn body_over_1mb_rejected_413(pool: PgPool) {
    let f = fx(&pool).await;
    let app = app(pool.clone()).await;
    let item = json!({"id":Uuid::new_v4(),"kind":"VIOLATION","payloadJson":"x".repeat(1_100_000)});
    let _ = f;
    let (s, v) = sync(&app, vec![item]).await;
    assert_eq!(s, StatusCode::PAYLOAD_TOO_LARGE);
    assert!(v["error"].is_string());
}

#[sqlx::test]
async fn violation_for_ineligible_exam_quarantined(pool: PgPool) {
    let f = fx(&pool).await;
    sqlx::query("UPDATE exams SET class_name='XII-B'")
        .execute(&pool)
        .await
        .unwrap();
    let app = app(pool.clone()).await;
    sync(&app, vec![violation(Uuid::new_v4(), f.exam, "APP_EXIT", 0)]).await;
    assert_eq!(
        (
            rows(&pool, "violations").await,
            rows(&pool, "rejected_items").await
        ),
        (0, 1)
    );
}

#[sqlx::test]
async fn deactivated_student_sync_403_no_rows_written(pool: PgPool) {
    let f = fx(&pool).await;
    sqlx::query("UPDATE students SET active=false")
        .execute(&pool)
        .await
        .unwrap();
    let app = app(pool.clone()).await;
    let (s, _) = sync(&app, vec![violation(Uuid::new_v4(), f.exam, "APP_EXIT", 0)]).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    assert_eq!(
        (
            rows(&pool, "violations").await,
            rows(&pool, "processed_items").await,
            rows(&pool, "rejected_items").await
        ),
        (0, 0, 0)
    );
}

#[sqlx::test]
async fn replayed_violation_and_submit_batch_keeps_counts(pool: PgPool) {
    let f = fx(&pool).await;
    let app = app(pool.clone()).await;
    let items = vec![
        violation(Uuid::new_v4(), f.exam, "APP_EXIT", 10),
        submit(Uuid::new_v4(), f.exam, f.end_ms - 1000),
    ];
    let a = sync(&app, items.clone()).await;
    let b = sync(&app, items).await;
    assert_eq!(a, b);
    assert_eq!(
        (
            rows(&pool, "violations").await,
            rows(&pool, "submissions").await,
            rows(&pool, "rejected_items").await
        ),
        (1, 1, 0)
    );
}

#[sqlx::test]
async fn violation_payload_nisn_ignored_session_nisn_used(pool: PgPool) {
    let f = fx(&pool).await;
    student(&pool, "222").await;
    let app = app(pool.clone()).await;
    let payload = json!({"nisn":"222","examId":f.exam,"category":"APP_EXIT","startedAt":1_700_000_000_000i64,"durationMs":0,"questionNo":1});
    let item = json!({"id":Uuid::new_v4(),"kind":"VIOLATION","payloadJson":payload.to_string()});
    sync(&app, vec![item]).await;
    let nisn: Vec<String> = sqlx::query_scalar("SELECT nisn FROM violations")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(nisn, vec!["111"]);
}

#[sqlx::test]
async fn future_started_at_clamped(pool: PgPool) {
    let f = fx(&pool).await;
    let app = app(pool.clone()).await;
    let far = f.end_ms + 10 * 24 * 3600 * 1000;
    let payload = json!({"examId":f.exam,"category":"APP_EXIT","startedAt":far,"durationMs":0,"questionNo":1});
    let item = json!({"id":Uuid::new_v4(),"kind":"VIOLATION","payloadJson":payload.to_string()});
    sync(&app, vec![item]).await;
    let (stored, now): (i64, i64) = sqlx::query_as(
        "SELECT (extract(epoch from started_at)*1000)::bigint, (extract(epoch from now())*1000)::bigint FROM violations",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(stored <= now && stored > now - 60_000, "clamped to now");
}

#[sqlx::test]
async fn negative_question_no_quarantined(pool: PgPool) {
    let f = fx(&pool).await;
    let app = app(pool.clone()).await;
    let payload = json!({"examId":f.exam,"category":"APP_EXIT","startedAt":1_700_000_000_000i64,"durationMs":0,"questionNo":-1});
    let item = json!({"id":Uuid::new_v4(),"kind":"VIOLATION","payloadJson":payload.to_string()});
    sync(&app, vec![item]).await;
    assert_eq!(
        (
            rows(&pool, "violations").await,
            rows(&pool, "rejected_items").await
        ),
        (0, 1)
    );
}
