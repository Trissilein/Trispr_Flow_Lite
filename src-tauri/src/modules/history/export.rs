//! Export: the entries of a range, oldest first, in one of three formats.
//! Times carry an explicit UTC offset because std has no local time; the
//! window passes the offset of the PC (`tz_offset_min`, minutes east of UTC),
//! which is also what "today" and "yesterday" are counted in.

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

/// `[from, to)` in Unix ms for `today`, `yesterday`, `7d` (today and the six
/// days before), `30d` (today and the 29 before) or `all`, in local days.
pub fn bounds(range: &str, now_ms: u64, off_min: i32) -> Result<(u64, u64), String> {
    let off = i64::from(off_min) * 60;
    let midnight = ((now_ms / 1000) as i64 + off).div_euclid(86_400) * 86_400 - off;
    let day = |back: i64| (midnight - back * 86_400).max(0) as u64 * 1000;
    match range {
        "today" => Ok((day(0), u64::MAX)),
        "yesterday" => Ok((day(1), day(0))),
        "7d" => Ok((day(6), u64::MAX)),
        "30d" => Ok((day(29), u64::MAX)),
        "all" => Ok((0, u64::MAX)),
        other => Err(format!("export: unknown range '{other}'")),
    }
}

/// `with_original`: add the texts that are not the final one under an entry (md,
/// txt): Whisper's text where it differs, and a refinement proposal that the
/// guard discarded. Both are earlier or rejected wordings of the same dictation,
/// which a clean export does not want; json always carries every field.
pub fn render(entries: &[Entry], format: Format, off_min: i32, with_original: bool) -> String {
    let extras = |e: &Entry| -> Vec<(&'static str, String)> {
        let mut v = Vec::new();
        if with_original && e.raw.trim() != e.text.trim() && !e.raw.trim().is_empty() {
            v.push(("Original", e.raw.trim().to_string()));
        }
        let rejected = e.stages.iter().filter_map(|s| s.output.as_deref());
        if with_original {
            v.extend(rejected.map(|o| ("Rejected suggestion", o.trim().to_string())));
        }
        v
    };
    match format {
        Format::Txt => entries
            .iter()
            .map(|e| {
                let mut s = format!("[{}] {}\n", stamp(e.at_ms, off_min), e.text);
                for (label, t) in extras(e) {
                    s.push_str(&format!("    {label}: {}\n", t.replace('\n', " ")));
                }
                s
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Format::Md => {
            let mut s = format!(
                "# Trispr Flow Lite history\n\n{} dictations, oldest first.\n",
                entries.len()
            );
            for e in entries {
                s.push_str(&format!("\n## {}\n\n", stamp(e.at_ms, off_min)));
                let mut meta = vec![format!("{:.1} s", e.duration_ms as f64 / 1000.0)];
                meta.extend(e.language.clone());
                meta.push(e.status().full());
                s.push_str(&format!("_{}_\n\n{}\n", meta.join(", "), e.text));
                for (label, t) in extras(e) {
                    s.push_str(&format!("\n> {label}: {}\n", t.replace('\n', "\n> ")));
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
                        "cleaned": e.cleaned,
                        "text": e.text,
                        "status": e.status().full(),
                        "outcome": e.outcome,
                        "reason": e.reason,
                        "pasted": e.pasted,
                        "stages": e.stages,
                        "transcribe_ms": e.transcribe_ms,
                        "refine_ms": e.refine_ms,
                        "whisper_model": e.whisper_model,
                        "engine_restarts": e.engine_restarts,
                    })
                })
                .collect();
            serde_json::to_string_pretty(&items).unwrap_or_else(|_| "[]".into()) + "\n"
        }
    }
}

/// The dictations of an export in the JSON format (what `render` makes): (the entries, items skipped). `Err`: one
/// sentence, nothing read. An item counts when it has a text and a time; the rest is skipped, not guessed.
pub fn parse(text: &str) -> Result<(Vec<Entry>, usize), String> {
    const NOT: &str = "This is not a history export of Trispr Flow Lite (use the JSON format).";
    let value: serde_json::Value = serde_json::from_str(text).map_err(|_| NOT.to_string())?;
    let items = value.as_array().ok_or(NOT)?;
    let entries: Vec<Entry> = items
        .iter()
        .filter(|i| i["text"].is_string() && i["at_ms"].is_u64())
        .filter_map(|i| serde_json::from_value(i.clone()).ok())
        .collect();
    if entries.is_empty() {
        return Err(if items.is_empty() {
            "This file holds no dictations."
        } else {
            NOT
        }
        .into());
    }
    let skipped = items.len() - entries.len();
    Ok((entries, skipped))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::history::store::Stage;

    fn entry(id: u64, at_ms: u64, raw: &str, text: &str, pasted: bool) -> Entry {
        Entry {
            id,
            at_ms,
            duration_ms: 2500,
            language: Some("de".into()),
            raw: raw.into(),
            text: text.into(),
            outcome: if pasted { "pasted" } else { "dropped" }.into(),
            reason: (!pasted).then(|| "silence".into()),
            pasted,
            ..Entry::default()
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
    fn ranges_count_local_days() {
        const DAY: u64 = 86_400_000;
        // 2026-11-21 12:30:15 UTC is 14:30 at +02:00; local midnight is 22:00 UTC the day before
        let midnight = T - (12 * 3600 + 30 * 60 + 15) * 1000 - 2 * 3600 * 1000;
        assert_eq!(bounds("today", T, 120), Ok((midnight, u64::MAX)));
        assert_eq!(bounds("yesterday", T, 120), Ok((midnight - DAY, midnight)));
        assert_eq!(bounds("7d", T, 120).unwrap().0, midnight - 6 * DAY);
        assert_eq!(bounds("30d", T, 120).unwrap().0, midnight - 29 * DAY);
        assert_eq!(bounds("all", T, 120), Ok((0, u64::MAX)));
        assert!(bounds("century", T, 0).is_err());
        // 23:30 UTC is already the next day at +01:00: that day starts at 23:00 UTC
        let utc_day = T - (12 * 3600 + 30 * 60 + 15) * 1000;
        let late = utc_day + (23 * 3600 + 30 * 60) * 1000;
        assert_eq!(bounds("today", late, 0).unwrap().0, utc_day);
        assert_eq!(
            bounds("today", late, 60).unwrap().0,
            utc_day + 23 * 3600 * 1000
        );
    }

    #[test]
    fn txt_has_one_block_per_entry_oldest_first() {
        let e = [
            entry(1, T, "r1", "Erster Text", true),
            entry(
                2,
                T + 60_000,
                "r2",
                "Zweiter
Text",
                true,
            ),
        ];
        let s = render(&e, Format::Txt, 120, false);
        assert_eq!(
            s,
            "[2026-11-21 14:30 +02:00] Erster Text

[2026-11-21 14:31 +02:00] Zweiter
Text
"
        );
        let s = render(&e[..1], Format::Txt, 120, true);
        assert_eq!(
            s,
            "[2026-11-21 14:30 +02:00] Erster Text
    Original: r1
"
        );
    }

    #[test]
    fn md_shows_the_original_only_on_request_and_only_when_it_differs() {
        let e = [
            entry(1, T, "ähm hallo welt", "Hallo Welt.", true),
            entry(2, T + 1000, "gleich", "gleich", false),
        ];
        let s = render(&e, Format::Md, 0, true);
        assert!(s.starts_with(
            "# Trispr Flow Lite history

2 dictations"
        ));
        assert!(s.contains(
            "## 2026-11-21 12:30 Z

_2.5 s, de, Raw only_

Hallo Welt.

> Original: ähm hallo welt
"
        ));
        assert!(s.contains(
            "_2.5 s, de, Not pasted: silence_

gleich
"
        ));
        assert_eq!(s.matches("> Original").count(), 1);
        assert!(!render(&e, Format::Md, 0, false).contains("Original"));
    }

    #[test]
    fn a_rejected_suggestion_follows_the_original_switch() {
        let mut e = entry(1, T, "das ist ein test", "Das ist ein Test.", true);
        e.stages = vec![Stage {
            module: "refinement".into(),
            outcome: "rejected".into(),
            reason: Some("translation".into()),
            ms: 300,
            model: None,
            detail: None,
            output: Some("This is a test.\nSecond line.".into()),
        }];
        let md = render(&[e.clone()], Format::Md, 0, true);
        assert!(md.contains("_2.5 s, de, Raw pasted: refinement rejected (translation)_"));
        assert!(md.contains("> Original: das ist ein test"));
        assert!(md.contains("> Rejected suggestion: This is a test.\n> Second line."));
        let txt = render(&[e.clone()], Format::Txt, 0, true);
        assert!(txt.contains("    Rejected suggestion: This is a test. Second line."));
        for f in [Format::Md, Format::Txt] {
            let out = render(&[e.clone()], f, 0, false);
            assert!(
                !out.contains("This is a test") && !out.contains("Original"),
                "{f:?}"
            );
        }
    }

    #[test]
    fn json_is_a_valid_array_with_all_fields() {
        let mut e = entry(7, T, "roh \"x\"", "Text ü", true);
        e.stages = vec![Stage {
            module: "refinement".into(),
            outcome: "changed".into(),
            reason: None,
            ms: 400,
            model: Some("q.gguf".into()),
            detail: None,
            output: Some("An English proposal.".into()),
        }];
        e.engine_restarts = 1;
        let s = render(&[e], Format::Json, 60, false);
        let v: serde_json::Value = serde_json::from_str(&s).unwrap();
        assert_eq!(v[0]["id"], 7);
        assert_eq!(v[0]["time"], "2026-11-21T13:30:15+01:00");
        assert_eq!(v[0]["raw"], "roh \"x\"");
        assert_eq!(v[0]["text"], "Text ü");
        assert_eq!(v[0]["pasted"], true);
        assert_eq!(v[0]["status"], "Refined");
        assert_eq!(v[0]["stages"][0]["model"], "q.gguf");
        assert_eq!(v[0]["stages"][0]["output"], "An English proposal.");
        assert_eq!(v[0]["engine_restarts"], 1);
        assert_eq!(render(&[], Format::Json, 0, false).trim(), "[]");
    }
}
