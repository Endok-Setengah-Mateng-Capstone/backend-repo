/// Neutralises spreadsheet formula injection: cells starting with `= + - @ \t \r` get a leading `'`.
pub fn safe_cell(s: &str) -> String {
    if s.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        format!("'{s}")
    } else {
        s.to_string()
    }
}
