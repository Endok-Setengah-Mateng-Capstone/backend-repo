use axum::response::IntoResponse;
/// Neutralizes spreadsheet formula injection: cells starting with `= + - @` (or tab/CR, per OWASP) get a `'` prefix.
pub fn safe_cell(s: &str) -> String {
    if s.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        format!("'{s}")
    } else {
        s.to_string()
    }
}

/// Excel-friendly CSV download: UTF-8 BOM, `;` delimiter (Indonesian locale), attachment filename.
/// Callers apply `safe_cell` to user-controlled cells. Write failures are internal errors.
pub fn csv_download(
    filename: &str,
    header: &[&str],
    rows: impl IntoIterator<Item = Vec<String>>,
) -> Result<axum::response::Response, crate::error::AppError> {
    use crate::error::AppError;
    let err = |e: &dyn std::fmt::Display| AppError::Internal(e.to_string());
    let mut w = csv::WriterBuilder::new()
        .delimiter(b';')
        .from_writer("\u{FEFF}".as_bytes().to_vec());
    w.write_record(header).map_err(|e| err(&e))?;
    for r in rows {
        w.write_record(r).map_err(|e| err(&e))?;
    }
    let body = w.into_inner().map_err(|e| err(&e))?;
    Ok((
        [
            (
                axum::http::header::CONTENT_TYPE,
                "text/csv; charset=utf-8".to_owned(),
            ),
            (
                axum::http::header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{filename}\""),
            ),
        ],
        body,
    )
        .into_response())
}
