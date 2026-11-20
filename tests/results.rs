#![allow(non_snake_case)]
mod common;
use axum::http::StatusCode;
use backend::guru::results::score;
use common::*;
use sqlx::PgPool;
use std::collections::BTreeSet;
use uuid::Uuid;

fn set(ids: &[Uuid]) -> BTreeSet<Uuid> {
    ids.iter().copied().collect()
}

#[test]
fn exactSetMatchOnly() {
    let (a, b, c) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    assert!(score(&set(&[a, b]), &set(&[b, a])));
    assert!(!score(&set(&[a, b]), &set(&[a])));
    assert!(!score(&set(&[a, b]), &set(&[a, b, c])));
    assert!(!score(&set(&[a]), &set(&[b])));
}

#[test]
fn emptySelectionWrong() {
    assert!(!score(&set(&[Uuid::new_v4()]), &set(&[])));
    assert!(!score(&set(&[]), &set(&[])));
}

struct Fx {
    exam: Uuid,
    /// (question id, correct option id, wrong option id)
    qs: Vec<(Uuid, Uuid, Uuid)>,
}

/// One exam with a question per entry in `points`; class filter optional.
async fn fixture(pool: &PgPool, points: &[f64], class: Option<&str>) -> Fx {
    let uid = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, username, name, role, password_hash) VALUES ($1,$2,'G','GURU','x')",
    )
    .bind(uid)
    .bind(format!("u-{uid}"))
    .execute(pool)
    .await
    .unwrap();
    let exam = Uuid::new_v4();
    sqlx::query("INSERT INTO exams (id,title,start_at,end_at,created_by,class_name) VALUES ($1,'UTS',now(),now(),$2,$3)")
        .bind(exam).bind(uid).bind(class).execute(pool).await.unwrap();
    let mut qs = vec![];
    for (i, p) in points.iter().enumerate() {
        let (q, ok, bad) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        sqlx::query("INSERT INTO questions (id,exam_id,no,text,qtype,points) VALUES ($1,$2,$3,'q','SINGLE',$4::float8::numeric)")
            .bind(q).bind(exam).bind(i as i32 + 1).bind(*p).execute(pool).await.unwrap();
        for (o, ord, c) in [(ok, 1, true), (bad, 2, false)] {
            sqlx::query(
                "INSERT INTO options (id,question_id,ord,text,is_correct) VALUES ($1,$2,$3,'o',$4)",
            )
            .bind(o)
            .bind(q)
            .bind(ord)
            .bind(c)
            .execute(pool)
            .await
            .unwrap();
        }
        qs.push((q, ok, bad));
    }
    Fx { exam, qs }
}

async fn student(pool: &PgPool, nisn: &str, name: &str, class: &str) {
    sqlx::query("INSERT INTO students (nisn,name,class_name,password_hash) VALUES ($1,$2,$3,'x')")
        .bind(nisn)
        .bind(name)
        .bind(class)
        .execute(pool)
        .await
        .unwrap();
}

async fn answer(pool: &PgPool, f: &Fx, nisn: &str, q: usize, selected: &str) {
    sqlx::query("INSERT INTO answers (exam_id,nisn,question_id,selected,answered_at) VALUES ($1,$2,$3,$4,now())")
        .bind(f.exam).bind(nisn).bind(f.qs[q].0).bind(selected).execute(pool).await.unwrap();
}

async fn submit(pool: &PgPool, f: &Fx, nisn: &str) {
    sqlx::query(
        "INSERT INTO submissions (exam_id,nisn,submitted_at) VALUES ($1,$2,'2026-11-20T02:10:00Z')",
    )
    .bind(f.exam)
    .bind(nisn)
    .execute(pool)
    .await
    .unwrap();
}

async fn results(pool: &PgPool, f: &Fx) -> serde_json::Value {
    let app = app(pool.clone()).await;
    let c = login_as(&app, pool, "GURU").await;
    let (s, v) = get_json(&app, &format!("/api/guru/exams/{}/results", f.exam), &c).await;
    assert_eq!(s, StatusCode::OK);
    v
}

#[sqlx::test(migrations = "./migrations")]
async fn unansweredQuestionCountsWrong(pool: PgPool) {
    let f = fixture(&pool, &[1.0, 1.0], None).await;
    student(&pool, "1", "Ani", "X").await;
    answer(&pool, &f, "1", 0, &f.qs[0].1.to_string()).await;
    submit(&pool, &f, "1").await;
    let v = results(&pool, &f).await;
    assert_eq!(v[0]["correct"], 1);
    assert_eq!(v[0]["total"], 2);
    assert_eq!(v[0]["nilai"], 50.0);
    assert_eq!(v[0]["status"], "SUDAH_KUMPUL");
    assert_eq!(v[0]["submittedAtWib"], "20/11/2026 09:10 WIB");
}

#[sqlx::test(migrations = "./migrations")]
async fn weightedNilaiUsesPoints(pool: PgPool) {
    let f = fixture(&pool, &[1.0, 3.0], None).await;
    student(&pool, "1", "Ani", "X").await;
    answer(&pool, &f, "1", 0, &f.qs[0].2.to_string()).await;
    answer(&pool, &f, "1", 1, &f.qs[1].1.to_string()).await;
    let v = results(&pool, &f).await;
    assert_eq!(v[0]["scorePoints"], 3.0);
    assert_eq!(v[0]["maxPoints"], 4.0);
    assert_eq!(v[0]["nilai"], 75.0);
}

#[sqlx::test(migrations = "./migrations")]
async fn zeroQuestionsNilaiZero(pool: PgPool) {
    let f = fixture(&pool, &[], None).await;
    student(&pool, "1", "Ani", "X").await;
    let v = results(&pool, &f).await;
    assert_eq!(v[0]["nilai"], 0.0);
    assert_eq!(v[0]["total"], 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn resultsIncludeViolationCount(pool: PgPool) {
    let f = fixture(&pool, &[1.0], None).await;
    student(&pool, "1", "Ani", "X").await;
    for cat in ["APP_EXIT", "COPY_PASTE", "ROTATION", "CLOCK_UNVERIFIED"] {
        sqlx::query("INSERT INTO violations (id,exam_id,nisn,category,started_at) VALUES ($1,$2,'1',$3,now())")
            .bind(Uuid::new_v4()).bind(f.exam).bind(cat).execute(&pool).await.unwrap();
    }
    assert_eq!(results(&pool, &f).await[0]["violationCount"], 2);
}

#[sqlx::test(migrations = "./migrations")]
async fn studentWithoutSubmissionMarkedBelumKumpul(pool: PgPool) {
    let f = fixture(&pool, &[1.0], Some("X")).await;
    student(&pool, "1", "Ani", "X").await;
    student(&pool, "2", "Budi", "Y").await; // other class, no activity: excluded
    student(&pool, "3", "Cici", "Y").await; // other class but answered: included
    answer(&pool, &f, "3", 0, "").await;
    let v = results(&pool, &f).await;
    assert_eq!(v.as_array().unwrap().len(), 2);
    assert_eq!(v[0]["nisn"], "1");
    assert_eq!(v[0]["status"], "BELUM_KUMPUL");
    assert!(v[0]["submittedAtWib"].is_null());
    assert_eq!(v[1]["nisn"], "3");
    assert_eq!(v[1]["correct"], 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn resultsCsvGuardsFormula(pool: PgPool) {
    let f = fixture(&pool, &[1.0], None).await;
    student(&pool, "1", "=cmd()", "X").await;
    let app = app(pool.clone()).await;
    let c = login_as(&app, &pool, "GURU").await;
    let (s, v) = get_json(&app, &format!("/api/guru/exams/{}/results.csv", f.exam), &c).await;
    assert_eq!(s, StatusCode::OK);
    let t = v.as_str().unwrap();
    assert!(t.starts_with('\u{FEFF}'));
    assert!(t.contains("NISN;Nama;Kelas"), "{t}");
    assert!(t.contains("'=cmd()"), "{t}");
    assert!(!t.contains(";=cmd()") && !t.contains("\n=cmd()"));
    let res = tower::ServiceExt::oneshot(
        app.clone(),
        axum::http::Request::get(format!("/api/guru/exams/{}/results.csv", f.exam))
            .header(axum::http::header::COOKIE, &c)
            .body(axum::body::Body::empty())
            .unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(
        res.headers()[axum::http::header::CONTENT_DISPOSITION],
        format!("attachment; filename=\"hasil-{}.csv\"", f.exam)
    );
    let (s, _) = get_json(&app, &format!("/api/guru/exams/{}/results", f.exam), "").await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrations = "./migrations")]
async fn oneThirdRoundsTo3333(pool: PgPool) {
    let f = fixture(&pool, &[1.0, 1.0, 1.0], None).await;
    student(&pool, "1", "Ani", "X").await;
    answer(&pool, &f, "1", 0, &f.qs[0].1.to_string()).await;
    let v = results(&pool, &f).await;
    assert_eq!(v[0]["nilai"], 33.33);
    assert_eq!(
        (&v[0]["scorePoints"], &v[0]["maxPoints"]),
        (&1.0.into(), &3.0.into())
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn pointsSumRoundedTo2Decimals(pool: PgPool) {
    let f = fixture(&pool, &[0.1, 0.2], None).await;
    student(&pool, "1", "Ani", "X").await;
    for i in 0..2 {
        answer(&pool, &f, "1", i, &f.qs[i].1.to_string()).await;
    }
    let v = results(&pool, &f).await;
    assert_eq!(
        (&v[0]["scorePoints"], &v[0]["maxPoints"]),
        (&0.3.into(), &0.3.into())
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn rosterByClassNoDuplicatesForInactiveWithAnswers(pool: PgPool) {
    let f = fixture(&pool, &[1.0, 1.0], Some("X")).await;
    for (n, name, class) in [
        ("1", "A", "X"),
        ("2", "B", "Y"),
        ("3", "C", "X"),
        ("4", "D", "Y"),
    ] {
        student(&pool, n, name, class).await;
    }
    sqlx::query("UPDATE students SET active=false WHERE nisn IN ('3','4')")
        .execute(&pool)
        .await
        .unwrap();
    for n in ["3", "4"] {
        answer(&pool, &f, n, 0, &f.qs[0].1.to_string()).await;
        answer(&pool, &f, n, 1, &f.qs[1].1.to_string()).await;
    }
    submit(&pool, &f, "4").await;
    let v = results(&pool, &f).await;
    let nisns: Vec<_> = v
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["nisn"].as_str().unwrap())
        .collect();
    assert_eq!(nisns, ["1", "3", "4"]);
}

#[sqlx::test(migrations = "./migrations")]
async fn garbageSelectionIsWrong(pool: PgPool) {
    let f = fixture(&pool, &[1.0, 1.0], None).await;
    student(&pool, "1", "Ani", "X").await;
    answer(&pool, &f, "1", 0, &format!("{},garbage", f.qs[0].1)).await;
    answer(&pool, &f, "1", 1, "garbage").await;
    let v = results(&pool, &f).await;
    assert_eq!((&v[0]["correct"], &v[0]["nilai"]), (&0.into(), &0.0.into()));
}
