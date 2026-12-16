//! Google Calendar iCal feed to `GoogleEvent`s (time zones, RRULE expansion).

use std::collections::{HashMap, HashSet};
use std::str::FromStr;

use chrono::{DateTime, Duration, NaiveDate, NaiveDateTime, SecondsFormat, TimeZone, Utc};
use chrono_tz::Tz;
use icalendar::parser::{Component, Property, read_calendar, unfold};

use crate::model::GoogleEvent;

const WINDOW_DAYS: i64 = 365;
/// Upper bound of expanded occurrences per series (the window is 2 years).
const MAX_OCCURRENCES: u16 = 5000;

#[derive(thiserror::Error, Debug)]
pub enum ImportError {
    #[error("to nie jest plik iCalendar")]
    NotCalendar,
    #[error("błąd parsowania: {0}")]
    Parse(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedFeed {
    pub events: Vec<GoogleEvent>,
    /// VEVENTs dropped for a missing UID or an unparsable DTSTART/DTEND/RRULE.
    pub skipped: usize,
}

/// A parsed DTSTART/DTEND/RECURRENCE-ID/EXDATE value.
#[derive(Clone, Copy)]
struct When {
    at: DateTime<Utc>,
    all_day: bool,
    tz: Tz,
}

fn param<'a>(prop: &'a Property<'_>, key: &str) -> Option<&'a str> {
    prop.params
        .iter()
        .find(|p| p.key.as_str().eq_ignore_ascii_case(key))
        .and_then(|p| p.val.as_ref())
        .map(|v| v.as_str().trim_matches('"'))
}

fn local_to_utc(tz: Tz, naive: NaiveDateTime) -> Option<DateTime<Utc>> {
    tz.from_local_datetime(&naive)
        .earliest()
        // Nonexistent local time (spring-forward gap): shift past the gap.
        .or_else(|| {
            tz.from_local_datetime(&(naive + Duration::hours(1)))
                .earliest()
        })
        .map(|dt| dt.with_timezone(&Utc))
}

fn date_to_utc(tz: Tz, date: NaiveDate) -> Option<DateTime<Utc>> {
    local_to_utc(tz, date.and_hms_opt(0, 0, 0)?)
}

/// Parses one value (without commas) of a date/date-time property.
fn parse_when(prop: &Property<'_>, value: &str, default_tz: Tz) -> Option<When> {
    let value = value.trim();
    let tz = param(prop, "TZID")
        .and_then(|name| Tz::from_str(name).ok())
        .unwrap_or(default_tz);
    let is_date = param(prop, "VALUE").is_some_and(|v| v.eq_ignore_ascii_case("DATE"))
        || (value.len() == 8 && !value.contains('T'));
    if is_date {
        let date = NaiveDate::parse_from_str(value, "%Y%m%d").ok()?;
        return Some(When {
            at: date_to_utc(tz, date)?,
            all_day: true,
            tz,
        });
    }
    if let Some(utc) = value.strip_suffix('Z') {
        let naive = NaiveDateTime::parse_from_str(utc, "%Y%m%dT%H%M%S").ok()?;
        return Some(When {
            at: naive.and_utc(),
            all_day: false,
            tz: Tz::UTC,
        });
    }
    let naive = NaiveDateTime::parse_from_str(value, "%Y%m%dT%H%M%S").ok()?;
    Some(When {
        at: local_to_utc(tz, naive)?,
        all_day: false,
        tz,
    })
}

fn when(comp: &Component<'_>, name: &str, default_tz: Tz) -> Option<When> {
    let prop = comp.find_prop(name)?;
    parse_when(prop, prop.val.as_str(), default_tz)
}

fn text(comp: &Component<'_>, name: &str) -> Option<String> {
    let prop = comp.find_prop(name)?;
    let value = prop.val.clone().unescape_text();
    let value = value.as_str().trim();
    (!value.is_empty()).then(|| value.to_string())
}

fn rfc3339(dt: DateTime<Utc>) -> String {
    dt.to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// Expands a series; `None` when the rule cannot be parsed or validated.
fn expand(
    rule: &str,
    start: &When,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> Option<Vec<DateTime<Utc>>> {
    let rrule_tz = rrule::Tz::from(start.tz);
    let dt_start = start.at.with_timezone(&rrule_tz);
    let rule = rrule::RRule::from_str(rule.trim())
        .ok()?
        .validate(dt_start)
        .ok()?;
    let set = rrule::RRuleSet::new(dt_start)
        .rrule(rule)
        .after(from.with_timezone(&rrule_tz))
        .before(to.with_timezone(&rrule_tz));
    let dates = set.all(MAX_OCCURRENCES).dates;
    Some(dates.into_iter().map(|d| d.with_timezone(&Utc)).collect())
}

/// End of an occurrence starting at `occ`, keeping the master's duration.
fn occurrence_end(
    master: &When,
    master_end: Option<When>,
    occ: DateTime<Utc>,
) -> Option<DateTime<Utc>> {
    let end = master_end?;
    if master.all_day {
        let days = (end.at.with_timezone(&end.tz).date_naive()
            - master.at.with_timezone(&master.tz).date_naive())
        .num_days();
        let date = occ.with_timezone(&master.tz).date_naive() + Duration::days(days);
        date_to_utc(master.tz, date)
    } else {
        Some(occ + (end.at - master.at))
    }
}

/// `default_tz` applies to floating times; the calendar's `X-WR-TIMEZONE` takes precedence.
pub fn parse_feed(
    ics: &str,
    now: DateTime<Utc>,
    default_tz: Tz,
) -> Result<ParsedFeed, ImportError> {
    if !ics.trim_start().starts_with("BEGIN:VCALENDAR") {
        return Err(ImportError::NotCalendar);
    }
    let unfolded = unfold(ics);
    let calendar = read_calendar(&unfolded).map_err(ImportError::Parse)?;
    let default_tz = calendar
        .properties
        .iter()
        .find(|p| p.name.as_str().eq_ignore_ascii_case("X-WR-TIMEZONE"))
        .and_then(|p| Tz::from_str(p.val.as_str().trim()).ok())
        .unwrap_or(default_tz);
    let from = now - Duration::days(WINDOW_DAYS);
    let to = now + Duration::days(WINDOW_DAYS);
    let in_window = |start: DateTime<Utc>, end: Option<DateTime<Utc>>| {
        start <= to && end.unwrap_or(start).max(start) >= from
    };

    let events: Vec<&Component<'_>> = calendar
        .components
        .iter()
        .filter(|c| c.name.as_str().eq_ignore_ascii_case("VEVENT"))
        .collect();

    // Instances overridden (or cancelled) via RECURRENCE-ID: (uid, original start).
    let mut overridden: HashSet<(String, DateTime<Utc>)> = HashSet::new();
    for c in &events {
        if let (Some(uid), Some(rid)) = (text(c, "UID"), when(c, "RECURRENCE-ID", default_tz)) {
            overridden.insert((uid, rid.at));
        }
    }

    let total = events.len();
    let mut skipped = 0usize;
    let mut skip = |uid: Option<&str>, reason: &str| {
        skipped += 1;
        tracing::warn!(
            uid = uid.unwrap_or("-"),
            reason,
            "pominięto zdarzenie z feedu"
        );
    };
    let mut out: Vec<GoogleEvent> = Vec::new();
    // (uid, recurrence_id) -> index in `out`; the store keys on the same pair.
    let mut seen: HashMap<(String, Option<String>), usize> = HashMap::new();
    for c in events {
        let cancelled = c
            .find_prop("STATUS")
            .is_some_and(|p| p.val.as_str().trim().eq_ignore_ascii_case("CANCELLED"));
        if cancelled {
            continue;
        }
        let Some(uid) = text(c, "UID") else {
            skip(None, "brak UID");
            continue;
        };
        let Some(start) = when(c, "DTSTART", default_tz) else {
            skip(Some(&uid), "nieprawidłowy DTSTART");
            continue;
        };
        let end = when(c, "DTEND", default_tz);
        if end.is_none() && c.find_prop("DTEND").is_some() {
            skip(Some(&uid), "nieprawidłowy DTEND");
            continue;
        }
        let make = |starts_at, ends_at, recurrence_id| GoogleEvent {
            uid: uid.clone(),
            recurrence_id,
            title: text(c, "SUMMARY").unwrap_or_default(),
            starts_at,
            ends_at,
            all_day: start.all_day,
            location: text(c, "LOCATION"),
            description: text(c, "DESCRIPTION"),
        };
        let mut push = |ev: GoogleEvent| {
            let key = (ev.uid.clone(), ev.recurrence_id.clone());
            match seen.get(&key) {
                Some(&i) => out[i] = ev,
                None => {
                    seen.insert(key, out.len());
                    out.push(ev);
                }
            }
        };

        let rid_prop = c.find_prop("RECURRENCE-ID");
        if rid_prop.is_some() && when(c, "RECURRENCE-ID", default_tz).is_none() {
            skip(Some(&uid), "nieprawidłowy RECURRENCE-ID");
            continue;
        }
        if let Some(rid) = when(c, "RECURRENCE-ID", default_tz) {
            if in_window(start.at, end.map(|e| e.at)) {
                push(make(start.at, end.map(|e| e.at), Some(rfc3339(rid.at))));
            }
            continue;
        }

        let rule = c.find_prop("RRULE").map(|p| p.val.as_str().to_string());
        let occurrences = match rule {
            None => {
                if in_window(start.at, end.map(|e| e.at)) {
                    push(make(start.at, end.map(|e| e.at), None));
                }
                continue;
            }
            Some(r) => match expand(&r, &start, from, to) {
                Some(o) => o,
                None => {
                    skip(Some(&uid), "nieprawidłowy RRULE");
                    continue;
                }
            },
        };

        let mut exdates: HashSet<DateTime<Utc>> = HashSet::new();
        for p in c
            .properties
            .iter()
            .filter(|p| p.name.as_str().eq_ignore_ascii_case("EXDATE"))
        {
            for v in p.val.as_str().split(',') {
                if let Some(w) = parse_when(p, v, start.tz) {
                    exdates.insert(w.at);
                }
            }
        }
        for occ in occurrences {
            if exdates.contains(&occ) || overridden.contains(&(uid.clone(), occ)) {
                continue;
            }
            let ends_at = occurrence_end(&start, end, occ);
            if in_window(occ, ends_at) {
                push(make(occ, ends_at, Some(rfc3339(occ))));
            }
        }
    }

    out.sort_by(|a, b| {
        a.starts_at
            .cmp(&b.starts_at)
            .then_with(|| a.uid.cmp(&b.uid))
    });
    if skipped > 0 && skipped == total {
        return Err(ImportError::Parse(format!(
            "wszystkie zdarzenia ({total}) są nieprawidłowe"
        )));
    }
    Ok(ParsedFeed {
        events: out,
        skipped,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Timelike};
    use chrono_tz::Europe::Warsaw;

    const FEED: &str = include_str!("../tests/fixtures/google.ics");

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2027, 1, 10, 12, 0, 0).unwrap()
    }

    fn utc(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(y, mo, d, h, mi, 0).unwrap()
    }

    fn feed() -> Vec<GoogleEvent> {
        parse_feed(FEED, now(), Warsaw).unwrap().events
    }

    fn by_uid(events: &[GoogleEvent], uid: &str) -> Vec<GoogleEvent> {
        events.iter().filter(|e| e.uid == uid).cloned().collect()
    }

    #[test]
    fn rejects_non_calendar() {
        assert!(matches!(
            parse_feed("<html>", now(), Warsaw),
            Err(ImportError::NotCalendar)
        ));
    }

    #[test]
    fn parses_tzid_utc_and_date_forms() {
        let events = feed();
        let a = &by_uid(&events, "evt-a@example.test")[0];
        assert_eq!(a.starts_at, utc(2027, 1, 12, 9, 0));
        assert_eq!(a.ends_at, Some(utc(2027, 1, 12, 10, 30)));
        assert!(!a.all_day);
        assert_eq!(a.recurrence_id, None);
        let c = &by_uid(&events, "evt-c@example.test")[0];
        assert!(c.all_day);
        assert_eq!(c.starts_at, utc(2027, 1, 31, 23, 0));
        assert_eq!(c.ends_at, Some(utc(2027, 2, 2, 23, 0)));
    }

    #[test]
    fn dst_boundary_keeps_local_hour() {
        let events = feed();
        let b = &by_uid(&events, "evt-b@example.test")[0];
        assert_eq!(b.starts_at, utc(2027, 3, 28, 8, 0));
        assert_eq!(b.starts_at.with_timezone(&Warsaw).hour(), 10);
    }

    #[test]
    fn unescapes_ical_text() {
        let events = feed();
        let a = &by_uid(&events, "evt-a@example.test")[0];
        assert_eq!(a.title, "Analiza 1, sala 122 - B4");
        assert_eq!(a.location.as_deref(), Some("sala 122, bud. B4"));
        let f = &by_uid(&events, "evt-f@example.test")[0];
        assert_eq!(f.title, "<script>alert(1)</script>");
        assert_eq!(
            f.description.as_deref(),
            Some("Pierwsza linia\nDruga linia, z przecinkiem")
        );
    }

    #[test]
    fn expands_rrule_and_honours_exdate() {
        let events = feed();
        let d = by_uid(&events, "evt-d@example.test");
        assert_eq!(d.len(), 2);
        assert!(d.iter().all(|e| e.recurrence_id.is_some()));
        assert_eq!(d[0].starts_at, utc(2027, 1, 19, 7, 0));
        assert_eq!(d[1].starts_at, utc(2027, 2, 2, 7, 0));
        assert_eq!(d[0].ends_at, Some(utc(2027, 1, 19, 8, 30)));
        assert_ne!(d[0].recurrence_id, d[1].recurrence_id);
    }

    #[test]
    fn recurrence_id_override_replaces_occurrence() {
        let events = feed();
        let h = by_uid(&events, "evt-h@example.test");
        // 13.01 and 27.01 expanded, 20.01 replaced by the override (moved to 21.01 15:00)
        let starts: Vec<_> = h.iter().map(|e| e.starts_at).collect();
        assert_eq!(
            starts,
            vec![
                utc(2027, 1, 13, 9, 0),
                utc(2027, 1, 21, 14, 0),
                utc(2027, 1, 27, 9, 0)
            ]
        );
        assert_eq!(h[1].title, "Cykl z wyjatkiem (przeniesiony)");
        let ids: std::collections::HashSet<_> = h.iter().map(|e| e.recurrence_id.clone()).collect();
        assert_eq!(ids.len(), 3);
        assert!(h.iter().all(|e| e.recurrence_id.is_some()));
    }

    #[test]
    fn old_rrule_is_clipped_to_window_and_until() {
        let events = feed();
        let i = by_uid(&events, "evt-i@example.test");
        assert_eq!(i.len(), 59);
        assert!(i.iter().all(|e| e.starts_at >= utc(2026, 1, 10, 0, 0)));
        assert!(i.iter().all(|e| e.starts_at <= utc(2027, 3, 1, 0, 0)));
    }

    #[test]
    fn skips_cancelled_and_out_of_window() {
        let events = feed();
        assert!(by_uid(&events, "evt-e@example.test").is_empty());
        assert!(by_uid(&events, "evt-g@example.test").is_empty());
    }

    #[test]
    fn result_is_sorted_by_start() {
        let events = feed();
        assert!(events.windows(2).all(|w| w[0].starts_at <= w[1].starts_at));
        assert!(!events.is_empty());
    }

    fn wrap(events: &str) -> String {
        format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{events}END:VCALENDAR\r\n")
    }

    const GOOD: &str = "BEGIN:VEVENT\r\nUID:ok@example.test\r\nDTSTART:20270112T090000Z\r\nSUMMARY:ok\r\nEND:VEVENT\r\n";

    #[test]
    fn fixture_has_no_skipped_events() {
        assert_eq!(parse_feed(FEED, now(), Warsaw).unwrap().skipped, 0);
    }

    #[test]
    fn malformed_dtstart_is_skipped_and_counted() {
        let ics = wrap(&format!(
            "{GOOD}BEGIN:VEVENT\r\nUID:bad@example.test\r\nDTSTART:2027011\r\nSUMMARY:x\r\nEND:VEVENT\r\n\
             BEGIN:VEVENT\r\nDTSTART:20270113T090000Z\r\nSUMMARY:no uid\r\nEND:VEVENT\r\n"
        ));
        let parsed = parse_feed(&ics, now(), Warsaw).unwrap();
        assert_eq!(parsed.skipped, 2);
        assert_eq!(parsed.events.len(), 1);
        assert_eq!(parsed.events[0].uid, "ok@example.test");
    }

    #[test]
    fn bogus_rrule_is_skipped_not_master() {
        let ics = wrap(&format!(
            "{GOOD}BEGIN:VEVENT\r\nUID:r@example.test\r\nDTSTART:20270113T090000Z\r\nRRULE:FREQ=BOGUS\r\nSUMMARY:x\r\nEND:VEVENT\r\n"
        ));
        let parsed = parse_feed(&ics, now(), Warsaw).unwrap();
        assert_eq!(parsed.skipped, 1);
        assert!(by_uid(&parsed.events, "r@example.test").is_empty());
        assert_eq!(parsed.events.len(), 1);
    }

    #[test]
    fn all_malformed_events_is_err() {
        let ics = wrap(
            "BEGIN:VEVENT\r\nUID:a@example.test\r\nDTSTART:2027011\r\nEND:VEVENT\r\n\
             BEGIN:VEVENT\r\nUID:b@example.test\r\nDTSTART:20270113T090000Z\r\nRRULE:FREQ=BOGUS\r\nEND:VEVENT\r\n",
        );
        assert!(matches!(
            parse_feed(&ics, now(), Warsaw),
            Err(ImportError::Parse(_))
        ));
    }

    #[test]
    fn default_zone_applies_to_floating_times_and_x_wr_timezone_wins() {
        let ev = "BEGIN:VEVENT\r\nUID:f@example.test\r\nDTSTART:20270120T100000\r\nSUMMARY:x\r\nEND:VEVENT\r\n";
        let kyiv = parse_feed(&wrap(ev), now(), chrono_tz::Europe::Kyiv).unwrap();
        assert_eq!(kyiv.events[0].starts_at, utc(2027, 1, 20, 8, 0));
        let ics = wrap(ev).replace(
            "BEGIN:VEVENT",
            "X-WR-TIMEZONE:Europe/London\r\nBEGIN:VEVENT",
        );
        let london = parse_feed(&ics, now(), chrono_tz::Europe::Kyiv).unwrap();
        assert_eq!(london.events[0].starts_at, utc(2027, 1, 20, 10, 0));
    }

    #[test]
    fn empty_calendar_is_ok_and_empty() {
        let parsed = parse_feed(&wrap(""), now(), Warsaw).unwrap();
        assert!(parsed.events.is_empty());
        assert_eq!(parsed.skipped, 0);
    }

    #[test]
    fn recurring_series_keeps_local_hour_across_dst() {
        let ics = wrap(
            "BEGIN:VEVENT\r\nUID:w@example.test\r\nDTSTART;TZID=Europe/Warsaw:20270320T100000\r\nDTEND;TZID=Europe/Warsaw:20270320T110000\r\nRRULE:FREQ=WEEKLY;COUNT=3\r\nSUMMARY:x\r\nEND:VEVENT\r\n",
        );
        let parsed = parse_feed(&ics, now(), Warsaw).unwrap();
        let starts: Vec<_> = parsed.events.iter().map(|e| e.starts_at).collect();
        assert_eq!(
            starts,
            vec![
                utc(2027, 3, 20, 9, 0),
                utc(2027, 3, 27, 9, 0),
                utc(2027, 4, 3, 8, 0)
            ]
        );
    }
}
