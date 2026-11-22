use super::{
    auth::RequireStudent,
    device::{bind_or_check, BindResult, DeviceId},
};
use crate::{error::AppError, extract::JsonBody, AppState};
use axum::{
    extract::{DefaultBodyLimit, State},
    routing::post,
    Json, Router,
};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, Postgres, Transaction};
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SyncItem {
    id: Uuid,
    kind: String,
    payload_json: String,
}

#[derive(Deserialize)]
struct SyncReq {
    items: Vec<SyncItem>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SyncRes {
    accepted_ids: Vec<Uuid>,
}

pub enum ItemOutcome {
    Applied,
    Duplicate,
    Quarantined(String),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AnswerPayload {
    exam_id: Uuid,
    question_id: Uuid,
    selected: Vec<Uuid>,
    answered_at: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ViolationPayload {
    exam_id: Uuid,
    category: String,
    started_at: i64,
    duration_ms: i64,
    question_no: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SubmitPayload {
    exam_id: Uuid,
    submitted_at: i64,
}

const MAX_ITEMS: usize = 200;
const MAX_BODY: usize = 1024 * 1024;

/// Same clamp as answers: a phone clock more than 5 min ahead is treated as "now", not rejected.
fn client_time(ms: i64) -> Option<DateTime<Utc>> {
    let t = DateTime::from_timestamp_millis(ms)?;
    let now = Utc::now();
    Some(if t > now + Duration::minutes(5) {
        now
    } else {
        t
    })
}

async fn eligible(
    tx: &mut PgConnection,
    exam_id: Uuid,
    class_name: &str,
) -> Result<bool, AppError> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM exams WHERE id = $1 AND status = 'PUBLISHED' \
         AND (class_name IS NULL OR class_name = $2))",
    )
    .bind(exam_id)
    .bind(class_name)
    .fetch_one(tx)
    .await?)
}

async fn violation(
    tx: &mut PgConnection,
    item: &SyncItem,
    nisn: &str,
    class_name: &str,
) -> Result<ItemOutcome, AppError> {
    let Ok(p) = serde_json::from_str::<ViolationPayload>(&item.payload_json) else {
        return quarantine("invalid payload");
    };
    // Unknown categories are stored on purpose: only the shape is validated.
    let shape_ok = (1..=32).contains(&p.category.len())
        && p.category
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b == b'_');
    if !shape_ok || p.duration_ms < 0 || p.question_no < 0 {
        return quarantine("invalid violation");
    }
    let Some(started_at) = client_time(p.started_at) else {
        return quarantine("invalid startedAt");
    };
    if !eligible(tx, p.exam_id, class_name).await? {
        return quarantine("exam not eligible");
    }
    sqlx::query(
        "INSERT INTO violations (id, exam_id, nisn, category, started_at, duration_ms, question_no) \
         VALUES ($1,$2,$3,$4,$5,$6,$7)",
    )
    .bind(item.id)
    .bind(p.exam_id)
    .bind(nisn)
    .bind(p.category)
    .bind(started_at)
    .bind(p.duration_ms)
    .bind(p.question_no)
    .execute(tx)
    .await?;
    Ok(ItemOutcome::Applied)
}

async fn submit(
    tx: &mut PgConnection,
    nisn: &str,
    class_name: &str,
    payload: &str,
) -> Result<ItemOutcome, AppError> {
    let Ok(p) = serde_json::from_str::<SubmitPayload>(payload) else {
        return quarantine("invalid payload");
    };
    let Some(submitted_at) = client_time(p.submitted_at) else {
        return quarantine("invalid submittedAt");
    };
    if !eligible(tx, p.exam_id, class_name).await? {
        return quarantine("exam not eligible");
    }
    sqlx::query(
        "INSERT INTO submissions (exam_id, nisn, submitted_at) VALUES ($1,$2,$3) \
         ON CONFLICT (exam_id, nisn) DO UPDATE SET submitted_at = LEAST(submissions.submitted_at, EXCLUDED.submitted_at)",
    )
    .bind(p.exam_id)
    .bind(nisn)
    .bind(submitted_at)
    .execute(tx)
    .await?;
    Ok(ItemOutcome::Applied)
}

fn quarantine(reason: &str) -> Result<ItemOutcome, AppError> {
    Ok(ItemOutcome::Quarantined(reason.into()))
}

async fn answer(
    tx: &mut PgConnection,
    nisn: &str,
    class_name: &str,
    payload: &str,
) -> Result<ItemOutcome, AppError> {
    let Ok(mut p) = serde_json::from_str::<AnswerPayload>(payload) else {
        return quarantine("invalid payload");
    };
    let Some(mut answered_at) = DateTime::from_timestamp_millis(p.answered_at) else {
        return quarantine("invalid answeredAt");
    };
    // ponytail: phones with a wrong clock must not lose answers; clamp instead of reject,
    // tolerance fixed at 5 min, make configurable if classes need it.
    let now = Utc::now();
    if answered_at > now + Duration::minutes(5) {
        answered_at = now;
    }
    let exam: Option<(DateTime<Utc>,)> = sqlx::query_as(
        "SELECT end_at FROM exams WHERE id = $1 AND status = 'PUBLISHED' \
         AND (class_name IS NULL OR class_name = $2)",
    )
    .bind(p.exam_id)
    .bind(class_name)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((end_at,)) = exam else {
        return quarantine("exam not eligible");
    };
    let belongs: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM questions WHERE id = $1 AND exam_id = $2)",
    )
    .bind(p.question_id)
    .bind(p.exam_id)
    .fetch_one(&mut *tx)
    .await?;
    if !belongs {
        return quarantine("question not in exam");
    }
    p.selected.sort();
    p.selected.dedup();
    let known: i64 =
        sqlx::query_scalar("SELECT count(*) FROM options WHERE question_id = $1 AND id = ANY($2)")
            .bind(p.question_id)
            .bind(&p.selected)
            .fetch_one(&mut *tx)
            .await?;
    if known != p.selected.len() as i64 {
        return quarantine("unknown option");
    }
    let selected = p
        .selected
        .iter()
        .map(Uuid::to_string)
        .collect::<Vec<_>>()
        .join(",");
    // Last write wins: an older answeredAt never overwrites a newer stored one.
    sqlx::query(
        "INSERT INTO answers (exam_id, nisn, question_id, selected, answered_at, late) \
         VALUES ($1,$2,$3,$4,$5,$6) \
         ON CONFLICT (exam_id, nisn, question_id) DO UPDATE \
         SET selected = EXCLUDED.selected, answered_at = EXCLUDED.answered_at, late = EXCLUDED.late \
         WHERE answers.answered_at <= EXCLUDED.answered_at",
    )
    .bind(p.exam_id)
    .bind(nisn)
    .bind(p.question_id)
    .bind(selected)
    .bind(answered_at)
    .bind(answered_at > end_at + Duration::minutes(2))
    .execute(&mut *tx)
    .await?;
    Ok(ItemOutcome::Applied)
}

/// Records the item id (dedupe) then applies its effect. The caller owns the transaction and
/// commits it for every outcome: validations are read-only, so a `Quarantined` item keeps its
/// `processed_items` row and (written by the caller) its `rejected_items` row, making replays Duplicates.
async fn ingest(
    tx: &mut Transaction<'_, Postgres>,
    st: &RequireStudent,
    dev: &str,
    item: &SyncItem,
) -> Result<ItemOutcome, AppError> {
    let fresh = sqlx::query(
        "INSERT INTO processed_items (id, nisn, kind) VALUES ($1,$2,$3) ON CONFLICT DO NOTHING",
    )
    .bind(item.id)
    .bind(&st.nisn)
    .bind(&item.kind)
    .execute(&mut **tx)
    .await?
    .rows_affected();
    if fresh == 0 {
        return Ok(ItemOutcome::Duplicate);
    }
    // The first item of an exam binds the device; later items from another one are quarantined.
    let exam_id = serde_json::from_str::<serde_json::Value>(&item.payload_json)
        .ok()
        .and_then(|v| v["examId"].as_str()?.parse::<Uuid>().ok());
    // Ineligible exams (draft, other class) never bind a device.
    if let Some(e) = exam_id {
        if eligible(tx, e, &st.class_name).await?
            && bind_or_check(tx, e, &st.nisn, dev, true).await? == BindResult::Mismatch
        {
            return quarantine("DEVICE_MISMATCH");
        }
    }
    let out = match item.kind.as_str() {
        "ANSWER" => answer(tx, &st.nisn, &st.class_name, &item.payload_json).await,
        "VIOLATION" => violation(tx, item, &st.nisn, &st.class_name).await,
        "SUBMIT" => submit(tx, &st.nisn, &st.class_name, &item.payload_json).await,
        _ => quarantine("unknown kind"),
    }?;
    // Applied implies a parsed, eligible exam id: contact counts as presence.
    if let (ItemOutcome::Applied, Some(e)) = (&out, exam_id) {
        sqlx::query(
            "INSERT INTO exam_presence (exam_id, nisn) VALUES ($1,$2) \
             ON CONFLICT (exam_id, nisn) DO UPDATE SET last_seen = now()",
        )
        .bind(e)
        .bind(&st.nisn)
        .execute(&mut **tx)
        .await?;
    }
    Ok(out)
}

async fn sync(
    State(app): State<AppState>,
    st: RequireStudent,
    DeviceId(dev): DeviceId,
    JsonBody(req): JsonBody<SyncReq>,
) -> Result<Json<SyncRes>, AppError> {
    if req.items.len() > MAX_ITEMS {
        return Err(AppError::PayloadTooLarge(
            "Terlalu banyak item (maks 200)".into(),
        ));
    }
    let mut accepted_ids = Vec::with_capacity(req.items.len());
    for item in &req.items {
        // One transaction per item: a failing item cannot roll back the rest of the batch.
        let mut tx = app.pool.begin().await?;
        match ingest(&mut tx, &st, &dev, item).await? {
            ItemOutcome::Applied | ItemOutcome::Duplicate => tx.commit().await?,
            ItemOutcome::Quarantined(reason) => {
                sqlx::query(
                    "INSERT INTO rejected_items (id, nisn, reason, payload) VALUES ($1,$2,$3,$4) \
                     ON CONFLICT DO NOTHING",
                )
                .bind(item.id)
                .bind(&st.nisn)
                .bind(reason)
                .bind(&item.payload_json)
                .execute(&mut *tx)
                .await?;
                tx.commit().await?;
            }
        }
        accepted_ids.push(item.id);
    }
    Ok(Json(SyncRes { accepted_ids }))
}

pub fn router() -> Router<AppState> {
    Router::new().route("/sync", post(sync).layer(DefaultBodyLimit::max(MAX_BODY)))
}
