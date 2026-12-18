//! Merged agenda entries rendered back to an iCalendar feed.

use chrono::{DateTime, Utc};
use chrono_tz::Tz;

use crate::agenda::{Entry, Source};

const MAX_LINE_OCTETS: usize = 75;

/// RFC 5545 TEXT escaping: `\`, `;`, `,` and newlines.
fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => out.push_str("\\\\"),
            ';' => out.push_str("\\;"),
            ',' => out.push_str("\\,"),
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push_str("\\n");
            }
            '\n' => out.push_str("\\n"),
            c => out.push(c),
        }
    }
    out
}

/// Appends `line` folded at 75 octets (CRLF + space), never inside a UTF-8 character.
fn push_folded(out: &mut String, line: &str) {
    let mut limit = MAX_LINE_OCTETS;
    let mut used = 0;
    for c in line.chars() {
        let len = c.len_utf8();
        if used + len > limit {
            out.push_str("\r\n ");
            // The leading space counts toward the octet limit.
            limit = MAX_LINE_OCTETS - 1;
            used = 0;
        }
        out.push(c);
        used += len;
    }
    out.push_str("\r\n");
}

fn utc_basic(t: DateTime<Utc>) -> String {
    t.format("%Y%m%dT%H%M%SZ").to_string()
}

fn local_date(t: DateTime<Utc>, tz: Tz) -> String {
    t.with_timezone(&tz).format("%Y%m%d").to_string()
}

/// `tz` is the presentation zone: it turns all-day instants (local midnight in UTC) back into dates.
pub fn render_feed(
    entries: &[Entry],
    cal_name: &str,
    host: &str,
    now: DateTime<Utc>,
    tz: Tz,
) -> String {
    let mut out = String::new();
    let mut line = |l: String| push_folded(&mut out, &l);
    line("BEGIN:VCALENDAR".into());
    line("VERSION:2.0".into());
    line("PRODID:-//terminy//PL".into());
    line("CALSCALE:GREGORIAN".into());
    line("METHOD:PUBLISH".into());
    line(format!("X-WR-CALNAME:{}", escape(cal_name)));
    line(format!("X-WR-TIMEZONE:{}", tz.name()));
    for e in entries {
        line("BEGIN:VEVENT".into());
        let uid = match e.source {
            Source::Extra => format!("{}@{host}", e.key),
            Source::Google => match e.key.rsplit_once('#') {
                // Occurrence: standalone event with a stable derived UID.
                Some((uid, rid)) => match DateTime::parse_from_rfc3339(rid) {
                    Ok(t) => format!("{uid}-{}", utc_basic(t.to_utc())),
                    Err(_) => e.key.clone(),
                },
                None => e.key.clone(),
            },
        };
        line(format!("UID:{}", uid.replace(|c: char| c.is_control(), "")));
        line(format!("DTSTAMP:{}", utc_basic(now)));
        if e.all_day {
            line(format!(
                "DTSTART;VALUE=DATE:{}",
                local_date(e.starts_at, tz)
            ));
            if let Some(end) = e.ends_at {
                line(format!("DTEND;VALUE=DATE:{}", local_date(end, tz)));
            }
        } else {
            line(format!("DTSTART:{}", utc_basic(e.starts_at)));
            if let Some(end) = e.ends_at {
                line(format!("DTEND:{}", utc_basic(end)));
            }
        }
        line(format!("SUMMARY:{}", escape(&e.title)));
        if let Some(loc) = e.location.as_deref().filter(|l| !l.is_empty()) {
            line(format!("LOCATION:{}", escape(loc)));
        }
        let mut parts: Vec<String> = Vec::new();
        if let Some(d) = e.description.as_deref().filter(|d| !d.is_empty()) {
            parts.push(escape(d));
        }
        parts.extend(e.notes.iter().map(|n| format!("Dopisek: {}", escape(n))));
        if !parts.is_empty() {
            line(format!("DESCRIPTION:{}", parts.join("\\n\\n")));
        }
        line("END:VEVENT".into());
    }
    line("END:VCALENDAR".into());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ics_import::parse_feed;
    use chrono::TimeZone;

    fn utc(y: i32, m: u32, d: u32, h: u32, mi: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(y, m, d, h, mi, 0).unwrap()
    }

    fn entry(key: &str, title: &str, start: DateTime<Utc>) -> Entry {
        Entry {
            source: if key.starts_with("extra-") {
                Source::Extra
            } else {
                Source::Google
            },
            key: key.into(),
            title: title.into(),
            starts_at: start,
            ends_at: None,
            all_day: false,
            location: None,
            description: None,
            notes: vec![],
            groups: None,
            groups_source: None,
        }
    }

    const WARSAW: Tz = chrono_tz::Europe::Warsaw;

    fn now() -> DateTime<Utc> {
        utc(2027, 1, 10, 12, 0)
    }

    fn unfolded(s: &str) -> String {
        s.replace("\r\n ", "")
    }

    #[test]
    fn feed_contains_google_and_extra_events() {
        let mut g = entry("abc123@google.com", "Analiza", utc(2027, 1, 20, 8, 0));
        g.ends_at = Some(utc(2027, 1, 20, 9, 30));
        g.location = Some("sala 1, bud. B-1; I piętro".into());
        let r = entry(
            "abc123@google.com#2027-01-27T08:00:00Z",
            "Analiza",
            utc(2027, 1, 27, 8, 0),
        );
        let x = entry("extra-7", "Wejściówka", utc(2027, 2, 1, 10, 0));
        let out = render_feed(&[g, r, x], "Terminy", "terminy.pamelo.pl", now(), WARSAW);
        assert!(out.starts_with("BEGIN:VCALENDAR\r\n"));
        assert!(out.ends_with("END:VCALENDAR\r\n"));
        for l in [
            "VERSION:2.0",
            "PRODID:-//terminy//PL",
            "CALSCALE:GREGORIAN",
            "METHOD:PUBLISH",
            "X-WR-CALNAME:Terminy",
            "X-WR-TIMEZONE:Europe/Warsaw",
            "UID:abc123@google.com\r\n",
            "UID:abc123@google.com-20270127T080000Z\r\n",
            "UID:extra-7@terminy.pamelo.pl",
            "DTSTART:20270120T080000Z",
            "DTEND:20270120T093000Z",
            "DTSTAMP:20270110T120000Z",
            "LOCATION:sala 1\\, bud. B-1\\; I piętro",
            "SUMMARY:Wejściówka",
        ] {
            assert!(out.contains(l), "missing {l:?} in\n{out}");
        }
        assert_eq!(out.matches("BEGIN:VEVENT").count(), 3);
        assert!(!out.contains("RRULE"));
        assert!(!out.contains("RECURRENCE-ID"));
    }

    #[test]
    fn notes_are_appended_to_description() {
        let mut e = entry("u1", "Kolokwium", utc(2027, 1, 20, 8, 0));
        e.description = Some("Zakres: 1-3".into());
        e.notes = vec!["Sala zmieniona".into(), "Przynieść kalkulator".into()];
        let out = unfolded(&render_feed(&[e], "T", "h", now(), WARSAW));
        assert!(out.contains(
            "DESCRIPTION:Zakres: 1-3\\n\\nDopisek: Sala zmieniona\\n\\nDopisek: Przynieść kalkulator\r\n"
        ), "{out}");
        let mut e2 = entry("u2", "X", utc(2027, 1, 20, 8, 0));
        e2.notes = vec!["Tylko dopisek".into()];
        let out = unfolded(&render_feed(&[e2], "T", "h", now(), WARSAW));
        assert!(
            out.contains("DESCRIPTION:Dopisek: Tylko dopisek\r\n"),
            "{out}"
        );
    }

    #[test]
    fn all_day_uses_value_date() {
        // Warsaw midnight: 22:00Z in summer, 23:00Z in winter.
        let mut e = entry("u1", "Święto", utc(2027, 1, 14, 23, 0));
        e.all_day = true;
        e.ends_at = Some(utc(2027, 1, 15, 23, 0));
        let mut s = entry("u2", "Lato", utc(2027, 6, 30, 22, 0));
        s.all_day = true;
        s.ends_at = Some(utc(2027, 7, 1, 22, 0));
        let out = render_feed(&[e, s], "T", "h", now(), WARSAW);
        assert!(out.contains("DTSTART;VALUE=DATE:20270115\r\n"), "{out}");
        assert!(out.contains("DTEND;VALUE=DATE:20270116\r\n"), "{out}");
        assert!(out.contains("DTSTART;VALUE=DATE:20270701\r\n"), "{out}");
        assert!(out.contains("DTEND;VALUE=DATE:20270702\r\n"), "{out}");
    }

    #[test]
    fn all_day_uses_configured_timezone() {
        // Kyiv (UTC+2 in winter) midnight of 2027-01-15 is 22:00Z the day before.
        let mut e = entry("extra-1", "Święto", utc(2027, 1, 14, 22, 0));
        e.all_day = true;
        e.ends_at = Some(utc(2027, 1, 15, 22, 0));
        let out = render_feed(&[e], "T", "h", now(), chrono_tz::Europe::Kyiv);
        assert!(out.contains("X-WR-TIMEZONE:Europe/Kyiv\r\n"), "{out}");
        assert!(out.contains("DTSTART;VALUE=DATE:20270115\r\n"), "{out}");
        assert!(out.contains("DTEND;VALUE=DATE:20270116\r\n"), "{out}");
    }

    #[test]
    fn long_lines_are_folded() {
        let title = "Zażółć gęślą jaźń ąęłńóśźż ".repeat(12);
        let e = entry("u1", &title, utc(2027, 1, 20, 8, 0));
        let out = render_feed(&[e], "T", "h", now(), WARSAW);
        for line in out.split("\r\n") {
            assert!(line.len() <= 75, "{} octets: {line}", line.len());
        }
        let un = unfolded(&out);
        assert!(un.contains(&format!("SUMMARY:{title}\r\n")));
        assert!(out.contains("\r\n "));
    }

    #[test]
    fn roundtrip_through_parse_feed() {
        let mut timed = entry("t1@google.com", "Egzamin", utc(2027, 1, 20, 8, 0));
        timed.ends_at = Some(utc(2027, 1, 20, 10, 0));
        let mut all = entry("d1@google.com", "Dzień wolny", utc(2027, 1, 21, 23, 0));
        all.all_day = true;
        all.ends_at = Some(utc(2027, 1, 22, 23, 0));
        let mut occ = entry(
            "r1@google.com#2027-01-27T08:00:00Z",
            "Wykład",
            utc(2027, 1, 27, 9, 0),
        );
        occ.ends_at = Some(utc(2027, 1, 27, 10, 30));
        let mut extra = entry("extra-3", "Dodatkowy, termin", utc(2027, 2, 2, 11, 15));
        extra.ends_at = Some(utc(2027, 2, 2, 12, 0));
        let mut input = vec![timed, all, occ, extra];
        let out = render_feed(&input, "Terminy", "terminy.pamelo.pl", now(), WARSAW);
        let parsed = parse_feed(&out, now(), WARSAW).unwrap();
        assert_eq!(parsed.skipped, 0);
        let mut got: Vec<_> = parsed
            .events
            .iter()
            .map(|e| (e.title.clone(), e.starts_at, e.ends_at, e.all_day))
            .collect();
        let mut want: Vec<_> = input
            .drain(..)
            .map(|e| (e.title, e.starts_at, e.ends_at, e.all_day))
            .collect();
        got.sort();
        want.sort();
        assert_eq!(got, want);
    }

    #[test]
    fn uid_with_newline_cannot_inject_property() {
        let e = entry("evil\r\nATTENDEE:mailto:x@y.z", "T", utc(2027, 1, 20, 8, 0));
        let out = render_feed(&[e], "T", "h", now(), WARSAW);
        assert!(!out.contains("\r\nATTENDEE"), "{out}");
        assert!(out.contains("UID:evilATTENDEE:mailto:x@y.z\r\n"), "{out}");
    }

    #[test]
    fn all_day_on_spring_dst_day_uses_local_date() {
        let mut e = entry("u1", "DST", utc(2027, 3, 27, 23, 0));
        e.all_day = true;
        e.ends_at = Some(utc(2027, 3, 28, 22, 0));
        let out = render_feed(&[e], "T", "h", now(), WARSAW);
        assert!(out.contains("DTSTART;VALUE=DATE:20270328\r\n"), "{out}");
        assert!(out.contains("DTEND;VALUE=DATE:20270329\r\n"), "{out}");
    }

    #[test]
    fn plain_uid_with_hash_is_kept_whole() {
        let e = entry("a#b@google.com", "T", utc(2027, 1, 20, 8, 0));
        let out = render_feed(&[e], "T", "h", now(), WARSAW);
        assert!(out.contains("UID:a#b@google.com\r\n"), "{out}");
    }
}
