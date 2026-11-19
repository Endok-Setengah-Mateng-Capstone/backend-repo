use crate::{
    error::AppError,
    guru::questions::{parse_points, validate, BAD_POINTS},
};
use axum::{
    body::Bytes,
    extract::{multipart::MultipartError, Multipart},
    http::StatusCode,
};
use serde::Serialize;
use std::collections::HashMap;

pub const MAX_CSV: usize = 1024 * 1024;

#[derive(Debug, PartialEq)]
pub struct StudentRow {
    pub nisn: String,
    pub name: String,
    pub class_name: String,
    pub password: String,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct RowError {
    pub line: usize,
    pub message: String,
}

fn err(line: usize, m: impl Into<String>) -> RowError {
    RowError {
        line,
        message: m.into(),
    }
}

/// CSV reader: strips a UTF-8 BOM, picks `;` or `,` from the first non-blank line, tolerates CRLF.
fn reader(bytes: &[u8]) -> csv::Reader<&[u8]> {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let first = bytes
        .split(|&b| b == b'\n')
        .find(|l| !l.iter().all(u8::is_ascii_whitespace))
        .unwrap_or(&[]);
    let delim = if first.contains(&b';') { b';' } else { b',' };
    csv::ReaderBuilder::new()
        .delimiter(delim)
        .has_headers(false)
        .flexible(true)
        .from_reader(bytes)
}

/// Reads the `file` multipart field (max 1 MB) shared by all CSV import routes.
pub async fn read_file(mut mp: Multipart) -> Result<Bytes, AppError> {
    let bad = || AppError::Unprocessable("Berkas CSV wajib diisi".into());
    let too_big = || AppError::Unprocessable("Berkas terlalu besar".into());
    // multipart read errors are body-limit hits (413) or malformed bodies
    let read_err = |e: MultipartError| {
        if e.status() == StatusCode::PAYLOAD_TOO_LARGE {
            too_big()
        } else {
            bad()
        }
    };
    let mut data = None;
    while let Some(field) = mp.next_field().await.map_err(read_err)? {
        if field.name() == Some("file") {
            data = Some(field.bytes().await.map_err(read_err)?);
            break;
        }
    }
    let data = data.ok_or_else(bad)?;
    if data.len() > MAX_CSV {
        return Err(too_big());
    }
    Ok(data)
}

/// Parses `nisn,nama,kelas,password` (delimiter `,` or `;`, optional UTF-8 BOM, blank lines skipped).
/// Line numbers are 1-based including the header. Any error means no rows are returned.
pub fn parse_students(bytes: &[u8]) -> Result<Vec<StudentRow>, Vec<RowError>> {
    let mut rdr = reader(bytes);
    let (mut rows, mut errors) = (Vec::new(), Vec::new());
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut header_seen = false;
    for rec in rdr.records() {
        let rec = match rec {
            Ok(r) => r,
            Err(e) => {
                let line = e.position().map_or(1, |p| p.line() as usize);
                errors.push(err(
                    line,
                    "Baris tidak bisa dibaca (bukan teks UTF-8 yang valid)",
                ));
                continue;
            }
        };
        let line = rec.position().map_or(1, |p| p.line() as usize);
        if rec.iter().all(|f| f.trim().is_empty()) {
            continue;
        }
        let f: Vec<&str> = rec.iter().map(str::trim).collect();
        if !header_seen {
            header_seen = true;
            let ok = f.len() == 4
                && ["nisn", "nama", "kelas", "password"]
                    .iter()
                    .zip(&f)
                    .all(|(h, c)| h.eq_ignore_ascii_case(c));
            if !ok {
                errors.push(err(line, "Header harus: nisn,nama,kelas,password"));
                break;
            }
            continue;
        }
        if f.len() != 4 {
            errors.push(err(line, "Jumlah kolom harus 4 (nisn,nama,kelas,password)"));
            continue;
        }
        let mut bad = false;
        if f[0].is_empty() || !f[0].bytes().all(|b| b.is_ascii_digit()) {
            errors.push(err(line, "NISN harus berupa angka"));
            bad = true;
        } else if let Some(first) = seen.get(f[0]) {
            errors.push(err(line, format!("NISN dobel dengan baris {first}")));
            bad = true;
        } else {
            seen.insert(f[0].to_owned(), line);
        }
        for (v, label) in [(f[1], "Nama"), (f[2], "Kelas"), (f[3], "Password")] {
            if v.is_empty() {
                errors.push(err(line, format!("{label} tidak boleh kosong")));
                bad = true;
            }
        }
        if !bad {
            rows.push(StudentRow {
                nisn: f[0].into(),
                name: f[1].into(),
                class_name: f[2].into(),
                password: f[3].into(),
            });
        }
    }
    if !header_seen && errors.is_empty() {
        errors.push(err(1, "Berkas kosong"));
    } else if rows.is_empty() && errors.is_empty() {
        errors.push(err(1, "Berkas tidak berisi data siswa"));
    }
    if errors.is_empty() {
        Ok(rows)
    } else {
        Err(errors)
    }
}

#[derive(Debug, PartialEq)]
pub struct QuestionRow {
    pub text: String,
    pub qtype: &'static str,
    pub options: Vec<String>,
    pub correct: Vec<bool>,
    pub points: f64,
}

const Q_HEADER: [&str; 9] = [
    "soal", "tipe", "opsi_a", "opsi_b", "opsi_c", "opsi_d", "opsi_e", "kunci", "poin",
];
const Q_HEADER_MSG: &str =
    "Header harus: soal,tipe,opsi_a,opsi_b,opsi_c,opsi_d,opsi_e,kunci[,poin]";

/// Validates one data row (`f` already trimmed, `with_poin` = header has the `poin` column).
fn question_row(f: &[&str], with_poin: bool) -> Result<QuestionRow, String> {
    let qtype = match f[1].to_ascii_uppercase().as_str() {
        "PG" => "SINGLE",
        "PGK" => "MULTI",
        _ => return Err("Tipe harus PG atau PGK".into()),
    };
    let options: Vec<String> = f[2..7].iter().map(|s| s.to_string()).collect();
    let n = options.iter().take_while(|o| !o.is_empty()).count();
    if options[n..].iter().any(|o| !o.is_empty()) {
        return Err("Opsi harus terisi berurutan mulai dari opsi_a".into());
    }
    let mut keys = Vec::new();
    for k in f[7].split(',').map(str::trim) {
        match k.as_bytes() {
            [c @ b'A'..=b'E'] | [c @ b'a'..=b'e']
                if ((c.to_ascii_uppercase() - b'A') as usize) < n =>
            {
                keys.push((c.to_ascii_uppercase() - b'A') as usize)
            }
            _ => return Err(format!("Kunci {k} tidak ada pada pilihan")),
        }
    }
    let points = match f.get(8).filter(|_| with_poin).map_or("", |p| *p) {
        "" => 1.0,
        p => parse_points(p).ok_or(BAD_POINTS)?,
    };
    let options = options[..n].to_vec();
    let correct = validate(f[0], qtype, &options, &keys).map_err(String::from)?;
    Ok(QuestionRow {
        text: f[0].into(),
        qtype,
        options,
        correct,
        points,
    })
}

/// Parses `soal,tipe,opsi_a..opsi_e,kunci[,poin]` (same BOM/delimiter/line rules as students).
/// Any error means no rows are returned.
pub fn parse_questions(bytes: &[u8]) -> Result<Vec<QuestionRow>, Vec<RowError>> {
    let mut rdr = reader(bytes);
    let (mut rows, mut errors) = (Vec::new(), Vec::new());
    let mut with_poin = None;
    for rec in rdr.records() {
        let rec = match rec {
            Ok(r) => r,
            Err(e) => {
                let line = e.position().map_or(1, |p| p.line() as usize);
                errors.push(err(
                    line,
                    "Baris tidak bisa dibaca (bukan teks UTF-8 yang valid)",
                ));
                continue;
            }
        };
        let line = rec.position().map_or(1, |p| p.line() as usize);
        if rec.iter().all(|f| f.trim().is_empty()) {
            continue;
        }
        let f: Vec<&str> = rec.iter().map(str::trim).collect();
        let Some(with_poin) = with_poin else {
            let ok = (f.len() == 8 || f.len() == 9)
                && Q_HEADER
                    .iter()
                    .zip(&f)
                    .all(|(h, c)| h.eq_ignore_ascii_case(c));
            if !ok {
                errors.push(err(line, Q_HEADER_MSG));
                break;
            }
            with_poin = Some(f.len() == 9);
            continue;
        };
        if f.len() != 8 + with_poin as usize {
            errors.push(err(
                line,
                format!("Jumlah kolom harus {}", 8 + with_poin as usize),
            ));
            continue;
        }
        match question_row(&f, with_poin) {
            Ok(r) => rows.push(r),
            Err(m) => errors.push(err(line, m)),
        }
    }
    if with_poin.is_none() && errors.is_empty() {
        errors.push(err(1, "Berkas kosong"));
    } else if rows.is_empty() && errors.is_empty() {
        errors.push(err(1, "Berkas tidak berisi soal"));
    }
    if errors.is_empty() {
        Ok(rows)
    } else {
        Err(errors)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_semicolon_with_bom() {
        let r =
            parse_students("\u{feff}nisn;nama;kelas;password\r\n\r\n111;Ani;XII;pw\r\n".as_bytes())
                .unwrap();
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].nisn, "111");
        assert_eq!(r[0].class_name, "XII");
    }

    #[test]
    fn delimiter_detected_after_leading_blank_lines_and_quoted_semicolon() {
        let r = parse_students(
            b"

  
nisn;nama;kelas;password
111;\"Ani; Binti\";XII;pw
",
        )
        .unwrap();
        assert_eq!(r[0].name, "Ani; Binti");
        let r = parse_students(
            b"nisn,nama,kelas,password
111,\"A;B\",XII,pw
",
        )
        .unwrap();
        assert_eq!(r[0].name, "A;B");
    }

    #[test]
    fn duplicate_nisn_in_file_reports_lines() {
        let e = parse_students(b"nisn,nama,kelas,password\n111,A,X,p\n\n222,B,X,p\n111,C,X,p\n")
            .unwrap_err();
        assert_eq!(e, vec![err(5, "NISN dobel dengan baris 2")]);
    }

    #[test]
    fn non_numeric_nisn_reports_line() {
        let e = parse_students(b"nisn,nama,kelas,password\n111,A,X,p\n12a,B,X,p\n").unwrap_err();
        assert_eq!(e, vec![err(3, "NISN harus berupa angka")]);
    }

    #[test]
    fn bad_header_wrong_columns_and_empty() {
        assert_eq!(parse_students(b"a,b\n1,2\n").unwrap_err()[0].line, 1);
        let e = parse_students(b"nisn,nama,kelas,password\n111,A,X\n").unwrap_err();
        assert_eq!(e[0].line, 2);
        assert_eq!(parse_students(b"").unwrap_err()[0].line, 1);
        assert_eq!(
            parse_students(b"nisn,nama,kelas,password\n").unwrap_err()[0].line,
            1
        );
    }
}

#[cfg(test)]
mod question_tests {
    use super::*;

    const H: &str = "soal,tipe,opsi_a,opsi_b,opsi_c,opsi_d,opsi_e,kunci,poin\n";

    #[test]
    fn pgk_key_ac_marks_two_correct() {
        let r = parse_questions(format!("{H}Q,PGK,a,b,c,d,,\"A,C\",\n").as_bytes()).unwrap();
        assert_eq!(r[0].qtype, "MULTI");
        assert_eq!(r[0].correct, [true, false, true, false]);
    }

    #[test]
    fn key_outside_options_reports_line() {
        let e = parse_questions(format!("{H}Q,PG,a,b,c,d,,A,\nQ,PG,a,b,c,d,,E,\n").as_bytes())
            .unwrap_err();
        assert_eq!(e, vec![err(3, "Kunci E tidak ada pada pilihan")]);
    }

    #[test]
    fn pg_with_multi_key_reports_line() {
        let e = parse_questions(format!("{H}Q,PG,a,b,,,,\"A,B\",\n").as_bytes()).unwrap_err();
        assert_eq!(e[0].line, 2);
    }

    #[test]
    fn semicolon_bom_parses() {
        let r = parse_questions(
            "\u{feff}soal;tipe;opsi_a;opsi_b;opsi_c;opsi_d;opsi_e;kunci\r\n\r\nQ;PG;a;b;;;;B\r\n"
                .as_bytes(),
        )
        .unwrap();
        assert_eq!(r[0].correct, [false, true]);
    }

    #[test]
    fn poin_comma_decimal_and_missing_column_default_one() {
        let r = parse_questions(
            format!("{H}Q,PG,a,b,,,,A,\"2,5\"\nQ,PG,a,b,,,,A,2.5\nQ,PG,a,b,,,,A,\n").as_bytes(),
        )
        .unwrap();
        assert_eq!(
            r.iter().map(|q| q.points).collect::<Vec<_>>(),
            [2.5, 2.5, 1.0]
        );
        let r =
            parse_questions(b"soal,tipe,opsi_a,opsi_b,opsi_c,opsi_d,opsi_e,kunci\nQ,PG,a,b,,,,A\n")
                .unwrap();
        assert_eq!(r[0].points, 1.0);
    }

    #[test]
    fn poin_out_of_range_reports_line() {
        let e = parse_questions(
            format!("{H}Q,PG,a,b,,,,A,1\nQ,PG,a,b,,,,A,0\nQ,PG,a,b,,,,A,101\nQ,PG,a,b,,,,A,x\n")
                .as_bytes(),
        )
        .unwrap_err();
        assert_eq!(e.iter().map(|r| r.line).collect::<Vec<_>>(), [3, 4, 5]);
    }
}
