use crate::error::AppError;
use chrono::{DateTime, NaiveDateTime, TimeZone, Utc};
use chrono_tz::Asia::Jakarta;

const FORM: &str = "%Y-%m-%dT%H:%M";

/// Parses a WIB wall-clock string `YYYY-MM-DDTHH:MM` into UTC.
pub fn wib_to_utc(input: &str) -> Result<DateTime<Utc>, AppError> {
    NaiveDateTime::parse_from_str(input, FORM)
        .ok()
        .filter(|_| input.len() == 16)
        .and_then(|n| Jakarta.from_local_datetime(&n).single())
        .map(|d| d.with_timezone(&Utc))
        .ok_or_else(|| AppError::Unprocessable("Format waktu tidak valid".into()))
}

/// `20/11/2026 07:30 WIB`
pub fn fmt_wib(t: DateTime<Utc>) -> String {
    format!("{} WIB", t.with_timezone(&Jakarta).format("%d/%m/%Y %H:%M"))
}

/// `2026-11-20T07:30`, for form prefill.
pub fn form_wib(t: DateTime<Utc>) -> String {
    t.with_timezone(&Jakarta).format(FORM).to_string()
}
