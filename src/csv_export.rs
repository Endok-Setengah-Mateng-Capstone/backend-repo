/// Neutralizes spreadsheet formula injection: cells starting with `= + - @` (or tab/CR, per OWASP) get a `'` prefix.
pub fn safe_cell(s: &str) -> String {
    if s.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        format!("'{s}")
    } else {
        s.to_string()
    }
}
