//! Export: all entries, oldest first, in one of three formats. Times carry an
//! explicit UTC offset because std has no local time; the settings window
//! passes the offset of the PC (`tz_offset_min`, minutes east of UTC).

use super::store::Entry;
use serde_json::json;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Format {
    Txt,
    Md,
    Json,
}

impl Format {
    /// Unknown names take the default, markdown.
    pub fn parse(s: &str) -> Format {
        match s.trim().to_ascii_lowercase().as_str() {
            "txt" => Format::Txt,
            "json" => Format::Json,
            _ => Format::Md,
        }
    }

    pub fn ext(self) -> &'static str {
        match self {
            Format::Txt => "txt",
            Format::Md => "md",
            Format::Json => "json",
        }
    }
}

/// Days since 1970-01-01 to (year, month, day), proleptic Gregorian.
fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// `(YYYY-MM-DD, HH:MM:SS, "+02:00")` of a Unix time in ms at the given offset.
fn parts(at_ms: u64, off_min: i32) -> (String, String, String) {
    let secs = (at_ms / 1000) as i64 + i64::from(off_min) * 60;
    let (y, m, d) = civil(secs.div_euclid(86_400));
    let t = secs.rem_euclid(86_400);
    let off = if off_min == 0 {
        "Z".to_string()
    } else {
        let a = off_min.abs();
        format!(
            "{}{:02}:{:02}",
            if off_min < 0 { '-' } else { '+' },
            a / 60,
            a % 60
        )
    };
    (
        format!("{y:04}-{m:02}-{d:02}"),
        format!("{:02}:{:02}:{:02}", t / 3600, t % 3600 / 60, t % 60),
        off,
    )
}

/// `YYYY-MM-DD HH:MM` plus the offset, for headings and lines.
fn stamp(at_ms: u64, off_min: i32) -> String {
    let (d, t, off) = parts(at_ms, off_min);
    format!("{d} {} {off}", &t[..5])
}

/// File name part `YYYYMMDD-HHMMSS`.
pub fn file_stamp(at_ms: u64, off_min: i32) -> String {
    let (d, t, _) = parts(at_ms, off_min);
    format!("{}-{}", d.replace('-', ""), t.replace(':', ""))
}

fn secs(ms: u64) -> String {
    format!("{:.1} s", ms as f64 / 1000.0)
}

pub fn render(entries: &[Entry], format: Format, off_min: i32) -> String {
    match format {
        Format::Txt => entries
            .iter()
            .map(|e| format!("[{}] {}\n", stamp(e.at_ms, off_min), e.text))
            .collect::<Vec<_>>()
            .join("\n"),
        Format::Md => {
            let mut s = format!(
                "# Trispr Flow Lite history\n\n{} dictations, oldest first.\n",
                entries.len()
            );
            for e in entries {
                s.push_str(&format!("\n## {}\n\n", stamp(e.at_ms, off_min)));
                let mut meta = vec![secs(e.duration_ms)];
                meta.extend(e.language.clone());
                if !e.pasted {
                    meta.push("not pasted".into());
                }
                s.push_str(&format!("_{}_\n\n{}\n", meta.join(", "), e.text));
                if e.raw.trim() != e.text.trim() && !e.raw.trim().is_empty() {
                    let raw = e.raw.trim().replace('\n', "\n> ");
                    s.push_str(&format!("\n> Raw: {raw}\n"));
                }
            }
            s
        }
        Format::Json => {
            let items: Vec<_> = entries
                .iter()
                .map(|e| {
                    let (d, t, off) = parts(e.at_ms, off_min);
                    json!({
                        "id": e.id,
                        "time": format!("{d}T{t}{off}"),
                        "at_ms": e.at_ms,
                        "duration_ms": e.duration_ms,
                        "language": e.language,
                        "raw": e.raw,
                        "text": e.text,
                        "pasted": e.pasted,
                    })
                })
                .collect();
            serde_json::to_string_pretty(&items).unwrap_or_else(|_| "[]".into()) + "\n"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: u64, at_ms: u64, raw: &str, text: &str, pasted: bool) -> Entry {
        Entry {
            id,
            at_ms,
            duration_ms: 2500,
            language: Some("de".into()),
            raw: raw.into(),
            text: text.into(),
            pasted,
        }
    }

    // 2026-11-21 12:30:15 UTC
    const T: u64 = 1_795_264_215_000;

    #[test]
    fn civil_dates_are_right() {
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(19_782), (2024, 2, 29));
        assert_eq!(
            parts(T, 0),
            ("2026-11-21".into(), "12:30:15".into(), "Z".into())
        );
        assert_eq!(parts(T, 120).1, "14:30:15");
        assert_eq!(parts(T, 120).2, "+02:00");
        // offset crosses midnight and goes negative
        assert_eq!(parts(T, 13 * 60).0, "2026-11-22");
        assert_eq!(parts(T, -13 * 60 - 30).2, "-13:30");
        assert_eq!(file_stamp(T, 60), "20261121-133015");
    }

    #[test]
    fn format_names_parse_with_a_default() {
        assert_eq!(Format::parse("TXT"), Format::Txt);
        assert_eq!(Format::parse(" json "), Format::Json);
        assert_eq!(Format::parse("md"), Format::Md);
        assert_eq!(Format::parse("docx"), Format::Md);
        assert_eq!(Format::Json.ext(), "json");
    }

    #[test]
    fn txt_has_one_block_per_entry_oldest_first() {
        let e = [
            entry(1, T, "r1", "Erster Text", true),
            entry(2, T + 60_000, "r2", "Zweiter\nText", true),
        ];
        let s = render(&e, Format::Txt, 120);
        assert_eq!(
            s,
            "[2026-11-21 14:30 +02:00] Erster Text\n\n[2026-11-21 14:31 +02:00] Zweiter\nText\n"
        );
    }

    #[test]
    fn md_shows_raw_only_when_it_differs() {
        let e = [
            entry(1, T, "ähm hallo welt", "Hallo Welt.", true),
            entry(2, T + 1000, "gleich", "gleich", false),
        ];
        let s = render(&e, Format::Md, 0);
        assert!(s.starts_with("# Trispr Flow Lite history\n\n2 dictations"));
        assert!(s.contains(
            "## 2026-11-21 12:30 Z\n\n_2.5 s, de_\n\nHallo Welt.\n\n> Raw: ähm hallo welt\n"
        ));
        assert!(s.contains("_2.5 s, de, not pasted_\n\ngleich\n"));
        assert_eq!(s.matches("> Raw").count(), 1);
    }

    #[test]
    fn json_is_a_valid_array_with_all_fields() {
        let e = [entry(7, T, "roh \"x\"", "Text ü", true)];
        let s = render(&e, Format::Json, 60);
        let v: serde_json::Value = serde_json::from_str(&s).unwrap();
        assert_eq!(v[0]["id"], 7);
        assert_eq!(v[0]["time"], "2026-11-21T13:30:15+01:00");
        assert_eq!(v[0]["raw"], "roh \"x\"");
        assert_eq!(v[0]["text"], "Text ü");
        assert_eq!(v[0]["pasted"], true);
        assert_eq!(render(&[], Format::Json, 0).trim(), "[]");
    }
}
