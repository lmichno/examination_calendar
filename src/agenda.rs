//! Pure presentation logic: merge, announcements, countdown, list and month views.

use crate::groups::{GroupRange, GroupsSource, parse_title};
use crate::model::{Announcement, ExtraEvent, GoogleEvent, GroupOverride, Note};
use chrono::{DateTime, Datelike, Days, Duration, NaiveDate, TimeZone, Utc};
use chrono_tz::Tz;
use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub enum Source {
    Google,
    Extra,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Entry {
    pub source: Source,
    /// Google: `uid` (+ `#recurrence_id`), extra: `extra-{id}`.
    pub key: String,
    pub title: String,
    pub starts_at: DateTime<Utc>,
    pub ends_at: Option<DateTime<Utc>>,
    pub all_day: bool,
    pub location: Option<String>,
    pub description: Option<String>,
    pub notes: Vec<String>,
    /// Groups the entry is for; `None` = everyone.
    pub groups: Option<GroupRange>,
    /// `None` when there are no groups and no override.
    pub groups_source: Option<GroupsSource>,
}

/// End used for "upcoming" and for intersecting grid days (exclusive).
pub fn effective_end(
    start: DateTime<Utc>,
    ends_at: Option<DateTime<Utc>>,
    all_day: bool,
    tz: Tz,
) -> DateTime<Utc> {
    match ends_at {
        Some(e) => e,
        // Next local midnight, so DST days (23 h / 25 h) stay one day.
        None if all_day => start
            .with_timezone(&tz)
            .date_naive()
            .checked_add_days(Days::new(1))
            .map(|d| day_start(d, tz))
            .unwrap_or(start),
        None => start
            .checked_add_signed(Duration::hours(1))
            .unwrap_or(start),
    }
}

impl Entry {
    /// End used for "upcoming" and for intersecting grid days (exclusive).
    pub fn effective_end(&self, tz: Tz) -> DateTime<Utc> {
        effective_end(self.starts_at, self.ends_at, self.all_day, tz)
    }
}

const MONTHS: [&str; 12] = [
    "styczeń",
    "luty",
    "marzec",
    "kwiecień",
    "maj",
    "czerwiec",
    "lipiec",
    "sierpień",
    "wrzesień",
    "październik",
    "listopad",
    "grudzień",
];

const MONTHS_GEN: [&str; 12] = [
    "stycznia",
    "lutego",
    "marca",
    "kwietnia",
    "maja",
    "czerwca",
    "lipca",
    "sierpnia",
    "września",
    "października",
    "listopada",
    "grudnia",
];

/// "20 stycznia".
pub fn day_genitive(d: NaiveDate) -> String {
    format!("{} {}", d.day(), MONTHS_GEN[d.month0() as usize])
}

fn month_name(month: u32) -> &'static str {
    MONTHS[(month as usize).saturating_sub(1) % 12]
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

fn sort_entries(v: &mut [Entry]) {
    v.sort_by(|a, b| {
        a.starts_at
            .cmp(&b.starts_at)
            .then_with(|| a.title.cmp(&b.title))
    });
}

/// Override for the event's UID if there is one, else the title marker.
pub fn effective_groups(
    g: &GoogleEvent,
    overrides: &[GroupOverride],
) -> (Option<GroupRange>, Option<GroupsSource>) {
    match overrides.iter().find(|o| o.google_uid == g.uid) {
        Some(o) => (o.groups, Some(GroupsSource::Override)),
        None => {
            let groups = parse_title(&g.title);
            (groups, groups.map(|_| GroupsSource::Title))
        }
    }
}

/// Google entries take groups from a manual override when there is one, else from the title.
pub fn merge(
    google: &[GoogleEvent],
    extras: &[ExtraEvent],
    notes: &[Note],
    overrides: &[GroupOverride],
) -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::with_capacity(google.len() + extras.len());
    for g in google {
        let key = match &g.recurrence_id {
            None => g.uid.clone(),
            Some(rid) => format!("{}#{rid}", g.uid),
        };
        let (groups, groups_source) = effective_groups(g, overrides);
        out.push(Entry {
            source: Source::Google,
            key,
            title: g.title.clone(),
            starts_at: g.starts_at,
            ends_at: g.ends_at,
            all_day: g.all_day,
            location: g.location.clone(),
            description: g.description.clone(),
            notes: notes
                .iter()
                .filter(|n| n.google_uid == g.uid)
                .map(|n| n.text.clone())
                .collect(),
            groups,
            groups_source,
        });
    }
    for e in extras {
        out.push(Entry {
            source: Source::Extra,
            key: format!("extra-{}", e.id),
            title: e.data.title.clone(),
            starts_at: e.data.starts_at,
            ends_at: e.data.ends_at,
            all_day: e.data.all_day,
            location: e.data.location.clone(),
            description: e.data.description.clone(),
            notes: Vec::new(),
            groups: parse_title(&e.data.title),
            groups_source: parse_title(&e.data.title).map(|_| GroupsSource::Title),
        });
    }
    sort_entries(&mut out);
    out
}

/// Overrides whose `google_uid` matches no current Google event.
pub fn orphan_overrides<'a>(
    overrides: &'a [GroupOverride],
    google: &[GoogleEvent],
) -> Vec<&'a GroupOverride> {
    overrides
        .iter()
        .filter(|o| !google.iter().any(|g| g.uid == o.google_uid))
        .collect()
}

/// `None` keeps everything; otherwise drops entries for other groups (ungrouped entries stay).
pub fn filter_group(mut entries: Vec<Entry>, group: Option<u8>) -> Vec<Entry> {
    if let Some(g) = group {
        entries.retain(|e| e.groups.is_none_or(|r| r.contains(g)));
    }
    entries
}

fn is_upcoming(e: &Entry, now: DateTime<Utc>, tz: Tz) -> bool {
    e.effective_end(tz) > now
}

fn starts_in_month(e: &Entry, year: i32, month: u32, tz: Tz) -> bool {
    let d = e.starts_at.with_timezone(&tz).date_naive();
    d.year() == year && d.month() == month
}

/// Highest group number among upcoming entries.
pub fn max_group(entries: &[Entry], now: DateTime<Utc>, tz: Tz) -> Option<u8> {
    entries
        .iter()
        .filter(|e| is_upcoming(e, now, tz))
        .filter_map(|e| e.groups.map(|g| g.to))
        .max()
}

/// Entries starting (local time) in the given month, sorted.
pub fn entries_in_month(entries: &[Entry], year: i32, month: u32, tz: Tz) -> Vec<Entry> {
    let mut v: Vec<Entry> = entries
        .iter()
        .filter(|e| starts_in_month(e, year, month, tz))
        .cloned()
        .collect();
    sort_entries(&mut v);
    v
}

/// Entries starting (local time) in the given month.
pub fn count_in_month(entries: &[Entry], year: i32, month: u32, tz: Tz) -> usize {
    entries
        .iter()
        .filter(|e| starts_in_month(e, year, month, tz))
        .count()
}

pub fn has_upcoming_in_month(
    entries: &[Entry],
    year: i32,
    month: u32,
    now: DateTime<Utc>,
    tz: Tz,
) -> bool {
    entries
        .iter()
        .any(|e| starts_in_month(e, year, month, tz) && is_upcoming(e, now, tz))
}

/// Earliest entry that has not started yet (a running one is not "next").
pub fn next_upcoming(entries: &[Entry], now: DateTime<Utc>) -> Option<&Entry> {
    entries.iter().filter(|e| e.starts_at > now).min_by(|a, b| {
        a.starts_at
            .cmp(&b.starts_at)
            .then_with(|| a.title.cmp(&b.title))
    })
}

/// Notes whose `google_uid` matches no current Google event.
pub fn orphan_notes<'a>(notes: &'a [Note], google: &[GoogleEvent]) -> Vec<&'a Note> {
    notes
        .iter()
        .filter(|n| !google.iter().any(|g| g.uid == n.google_uid))
        .collect()
}

pub fn active_announcements(all: &[Announcement], now: DateTime<Utc>) -> Vec<Announcement> {
    all.iter()
        .filter(|a| {
            a.data.starts_at.is_none_or(|s| s <= now) && a.data.ends_at.is_none_or(|e| now < e)
        })
        .cloned()
        .collect()
}

pub fn countdown(start: DateTime<Utc>, now: DateTime<Utc>, tz: Tz) -> Option<String> {
    let days =
        (start.with_timezone(&tz).date_naive() - now.with_timezone(&tz).date_naive()).num_days();
    match days {
        d if d < 0 => None,
        0 => Some("dziś".to_string()),
        1 => Some("jutro".to_string()),
        n => Some(format!("za {n} dni")),
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Group {
    pub label: String,
    pub entries: Vec<Entry>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ListView {
    pub upcoming: Vec<Group>,
    /// Newest first.
    pub past: Vec<Entry>,
}

pub fn list_view(entries: &[Entry], now: DateTime<Utc>, tz: Tz) -> ListView {
    let today = now.with_timezone(&tz).date_naive();
    let this_sunday = today + Duration::days(6 - i64::from(today.weekday().num_days_from_monday()));
    let next_sunday = this_sunday + Duration::days(7);

    let mut sorted = entries.to_vec();
    sort_entries(&mut sorted);

    let mut upcoming: Vec<Group> = Vec::new();
    let mut past: Vec<Entry> = Vec::new();
    for e in sorted {
        if e.effective_end(tz) <= now {
            past.push(e);
            continue;
        }
        let d = e.starts_at.with_timezone(&tz).date_naive();
        let label = if d <= this_sunday {
            "Ten tydzień".to_string()
        } else if d <= next_sunday {
            "Przyszły tydzień".to_string()
        } else {
            format!("{} {}", capitalize(month_name(d.month())), d.year())
        };
        match upcoming.last_mut() {
            Some(g) if g.label == label => g.entries.push(e),
            _ => upcoming.push(Group {
                label,
                entries: vec![e],
            }),
        }
    }
    past.sort_by(|a, b| {
        b.starts_at
            .cmp(&a.starts_at)
            .then_with(|| a.title.cmp(&b.title))
    });
    ListView { upcoming, past }
}

#[derive(Debug, Clone, Serialize)]
pub struct Day {
    pub date: NaiveDate,
    pub in_month: bool,
    pub today: bool,
    pub entries: Vec<Entry>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MonthGrid {
    pub year: i32,
    pub month: u32,
    pub title: String,
    /// "YYYY-MM"
    pub prev: String,
    /// "YYYY-MM"
    pub next: String,
    pub weeks: Vec<[Day; 7]>,
}

/// First instant of the local calendar day, in UTC.
fn day_start(date: NaiveDate, tz: Tz) -> DateTime<Utc> {
    for h in 0..4 {
        if let Some(t) = tz
            .from_local_datetime(&date.and_hms_opt(h, 0, 0).expect("valid time"))
            .earliest()
        {
            return t.with_timezone(&Utc);
        }
    }
    date.and_hms_opt(0, 0, 0).expect("valid time").and_utc()
}

fn intersects(e: &Entry, from: DateTime<Utc>, to: DateTime<Utc>, tz: Tz) -> bool {
    let end = e.effective_end(tz);
    if end <= e.starts_at {
        e.starts_at >= from && e.starts_at < to
    } else {
        e.starts_at < to && end > from
    }
}

pub fn month_grid(
    entries: &[Entry],
    year: i32,
    month: u32,
    now: DateTime<Utc>,
    tz: Tz,
) -> MonthGrid {
    let today = now.with_timezone(&tz).date_naive();
    let in_range = |y: i32, m: u32| (1970..=9999).contains(&y) && (1..=12).contains(&m);
    let (year, month) = if in_range(year, month) {
        (year, month)
    } else if in_range(today.year(), today.month()) {
        (today.year(), today.month())
    } else {
        (1970, 1)
    };
    // Year 1970..=9999 and month 1..=12 are guaranteed here, so all date
    // arithmetic below stays far from chrono's range limits.
    let first = NaiveDate::from_ymd_opt(year, month, 1).expect("guarded year and month");
    let (py, pm) = if month == 1 {
        (year - 1, 12)
    } else {
        (year, month - 1)
    };
    let (ny, nm) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    let next_first = NaiveDate::from_ymd_opt(ny, nm, 1).expect("valid");
    let last = next_first - Duration::days(1);

    let start = first - Duration::days(i64::from(first.weekday().num_days_from_monday()));
    let end = last + Duration::days(6 - i64::from(last.weekday().num_days_from_monday()));
    let n_weeks = ((end - start).num_days() + 1) / 7;

    let mut sorted = entries.to_vec();
    sort_entries(&mut sorted);

    let weeks = (0..n_weeks)
        .map(|w| {
            std::array::from_fn(|i| {
                let date = start + Duration::days(w * 7 + i as i64);
                let from = day_start(date, tz);
                let to = day_start(date + Duration::days(1), tz);
                Day {
                    date,
                    in_month: date.month() == month && date.year() == year,
                    today: date == today,
                    entries: sorted
                        .iter()
                        .filter(|e| intersects(e, from, to, tz))
                        .cloned()
                        .collect(),
                }
            })
        })
        .collect();

    MonthGrid {
        year,
        month,
        title: format!("{} {year}", capitalize(month_name(month))),
        prev: format!("{py:04}-{pm:02}"),
        next: format!("{ny:04}-{nm:02}"),
        weeks,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Level, NewAnnouncement, NewExtraEvent};
    use chrono::TimeZone;
    use chrono_tz::Europe::Warsaw;

    fn utc(y: i32, m: u32, d: u32, h: u32, mi: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(y, m, d, h, mi, 0).unwrap()
    }

    fn now() -> DateTime<Utc> {
        utc(2027, 1, 10, 12, 0)
    }

    fn gev(uid: &str, rid: Option<&str>, title: &str, start: DateTime<Utc>) -> GoogleEvent {
        GoogleEvent {
            uid: uid.into(),
            recurrence_id: rid.map(String::from),
            title: title.into(),
            starts_at: start,
            ends_at: None,
            all_day: false,
            location: None,
            description: None,
        }
    }

    fn extra(id: i64, title: &str, start: DateTime<Utc>) -> ExtraEvent {
        ExtraEvent {
            id,
            data: NewExtraEvent {
                title: title.into(),
                starts_at: start,
                ends_at: None,
                all_day: false,
                location: None,
                description: None,
            },
        }
    }

    fn entry(title: &str, start: DateTime<Utc>) -> Entry {
        merge(&[gev(title, None, title, start)], &[], &[], &[]).remove(0)
    }

    fn note(id: i64, uid: &str, text: &str) -> Note {
        Note {
            id,
            google_uid: uid.into(),
            text: text.into(),
        }
    }

    #[test]
    fn merge_attaches_notes_to_all_occurrences() {
        let g = [
            gev("u1", Some("20270111"), "Analiza", utc(2027, 1, 11, 8, 0)),
            gev("u1", Some("20270118"), "Analiza", utc(2027, 1, 18, 8, 0)),
            gev("u2", None, "Fizyka", utc(2027, 1, 12, 8, 0)),
        ];
        let e = [extra(7, "Konsultacje", utc(2027, 1, 11, 7, 0))];
        let n = [note(1, "u1", "sala 12")];
        let out = merge(&g, &e, &n, &[]);
        assert_eq!(out.len(), 4);
        assert_eq!(out[0].key, "extra-7");
        assert_eq!(out[0].source, Source::Extra);
        assert_eq!(out[1].key, "u1#20270111");
        assert_eq!(out[1].notes, vec!["sala 12".to_string()]);
        assert_eq!(out[2].key, "u2");
        assert!(out[2].notes.is_empty());
        assert_eq!(out[3].key, "u1#20270118");
        assert_eq!(out[3].notes, vec!["sala 12".to_string()]);
    }

    #[test]
    fn orphan_notes_detects_missing_uid() {
        let g = [gev("u1", None, "A", utc(2027, 1, 11, 8, 0))];
        let n = [note(1, "u1", "ok"), note(2, "gone", "sierota")];
        let o = orphan_notes(&n, &g);
        assert_eq!(o.len(), 1);
        assert_eq!(o[0].id, 2);
    }

    #[test]
    fn active_announcements_respects_window() {
        let mk = |id, s, e| Announcement {
            id,
            data: NewAnnouncement {
                text: format!("a{id}"),
                level: Level::Info,
                starts_at: s,
                ends_at: e,
            },
        };
        let all = [
            mk(1, Some(utc(2027, 1, 11, 0, 0)), None),
            mk(2, None, Some(utc(2027, 1, 9, 0, 0))),
            mk(3, None, None),
            mk(
                4,
                Some(utc(2027, 1, 10, 12, 0)),
                Some(utc(2027, 1, 10, 12, 1)),
            ),
            mk(5, None, Some(utc(2027, 1, 10, 12, 0))),
        ];
        let ids: Vec<i64> = active_announcements(&all, now())
            .iter()
            .map(|a| a.id)
            .collect();
        assert_eq!(ids, vec![3, 4]);
    }

    #[test]
    fn countdown_labels() {
        let c = |s| countdown(s, now(), Warsaw);
        assert_eq!(c(utc(2027, 1, 10, 18, 0)).as_deref(), Some("dziś"));
        assert_eq!(c(utc(2027, 1, 10, 9, 0)).as_deref(), Some("dziś"));
        assert_eq!(c(utc(2027, 1, 11, 8, 0)).as_deref(), Some("jutro"));
        assert_eq!(c(utc(2027, 1, 13, 8, 0)).as_deref(), Some("za 3 dni"));
        assert_eq!(c(utc(2027, 1, 9, 12, 0)), None);
        assert_eq!(c(utc(2027, 1, 10, 23, 30)).as_deref(), Some("jutro"));
    }

    #[test]
    fn list_groups_by_week_then_month() {
        let es = vec![
            entry("c", utc(2027, 2, 3, 8, 0)),
            entry("a", utc(2027, 1, 11, 8, 0)),
            entry("b", utc(2027, 1, 18, 8, 0)),
        ];
        let v = list_view(&es, now(), Warsaw);
        let labels: Vec<&str> = v.upcoming.iter().map(|g| g.label.as_str()).collect();
        assert_eq!(labels, ["Przyszły tydzień", "Styczeń 2027", "Luty 2027"]);
        assert!(v.past.is_empty());
    }

    #[test]
    fn this_week_includes_ongoing_entries() {
        let mut g = gev("x", None, "Trwa", utc(2027, 1, 8, 8, 0));
        g.ends_at = Some(utc(2027, 1, 12, 8, 0));
        let es = merge(
            &[g, gev("y", None, "Dziś", utc(2027, 1, 10, 15, 0))],
            &[],
            &[],
            &[],
        );
        let v = list_view(&es, now(), Warsaw);
        assert_eq!(v.upcoming.len(), 1);
        assert_eq!(v.upcoming[0].label, "Ten tydzień");
        assert_eq!(v.upcoming[0].entries.len(), 2);
    }

    #[test]
    fn past_entries_are_newest_first() {
        let es = vec![
            entry("old", utc(2027, 1, 3, 8, 0)),
            entry("newer", utc(2027, 1, 8, 8, 0)),
            entry("mid", utc(2027, 1, 5, 8, 0)),
            entry("later", utc(2027, 1, 20, 8, 0)),
        ];
        let v = list_view(&es, now(), Warsaw);
        let t: Vec<&str> = v.past.iter().map(|e| e.title.as_str()).collect();
        assert_eq!(t, ["newer", "mid", "old"]);
        assert_eq!(v.upcoming.len(), 1);
    }

    #[test]
    fn month_grid_starts_on_monday_and_marks_today() {
        let g = month_grid(&[], 2027, 1, now(), Warsaw);
        assert_eq!(
            g.weeks[0][0].date,
            NaiveDate::from_ymd_opt(2026, 12, 28).unwrap()
        );
        assert_eq!(g.weeks.len(), 5);
        let today: Vec<_> = g.weeks.iter().flatten().filter(|d| d.today).collect();
        assert_eq!(today.len(), 1);
        assert_eq!(today[0].date, NaiveDate::from_ymd_opt(2027, 1, 10).unwrap());
        assert_eq!(g.title, "Styczeń 2027");
        assert_eq!(g.prev, "2026-12");
        assert_eq!(g.next, "2027-02");
        assert!(!g.weeks[0][0].in_month);
        assert!(g.weeks[0][4].in_month);
    }

    #[test]
    fn month_grid_year_rollover_next() {
        let g = month_grid(&[], 2026, 12, now(), Warsaw);
        assert_eq!(g.next, "2027-01");
        assert_eq!(g.prev, "2026-11");
    }

    #[test]
    fn multi_day_entry_appears_on_each_day() {
        // all-day 1-3 Feb (end exclusive): 2027-02-01 00:00 Warsaw = 2027-01-31T23:00Z
        let mut a = gev("a", None, "Sesja", utc(2027, 1, 31, 23, 0));
        a.all_day = true;
        a.ends_at = Some(utc(2027, 2, 2, 23, 0));
        // 23:00-01:00 Warsaw on 5-6 Feb
        let mut b = gev("b", None, "Noc", utc(2027, 2, 5, 22, 0));
        b.ends_at = Some(utc(2027, 2, 6, 0, 0));
        let es = merge(&[a, b], &[], &[], &[]);
        let g = month_grid(&es, 2027, 2, now(), Warsaw);
        let on = |d: u32| -> Vec<String> {
            g.weeks
                .iter()
                .flatten()
                .find(|x| x.in_month && x.date.day() == d)
                .unwrap()
                .entries
                .iter()
                .map(|e| e.key.clone())
                .collect()
        };
        assert_eq!(on(1), ["a"]);
        assert_eq!(on(2), ["a"]);
        assert!(on(3).is_empty());
        assert_eq!(on(5), ["b"]);
        assert_eq!(on(6), ["b"]);
        assert!(on(7).is_empty());
        let l = list_view(&es, now(), Warsaw);
        let n: usize = l.upcoming.iter().map(|g| g.entries.len()).sum();
        assert_eq!(n, 2);
    }

    fn all_day_no_end(uid: &str, start: DateTime<Utc>) -> Entry {
        let mut g = gev(uid, None, uid, start);
        g.all_day = true;
        entry_from(g)
    }

    fn entry_from(g: GoogleEvent) -> Entry {
        merge(&[g], &[], &[], &[]).remove(0)
    }

    fn keys_on(g: &MonthGrid, month: u32, day: u32) -> Vec<String> {
        g.weeks
            .iter()
            .flatten()
            .find(|d| d.date.month() == month && d.date.day() == day)
            .unwrap()
            .entries
            .iter()
            .map(|e| e.key.clone())
            .collect()
    }

    #[test]
    fn month_grid_extreme_year_falls_back() {
        for (y, m) in [(262142, 12), (-5, 1), (2027, 0), (2027, 13), (i32::MAX, 12)] {
            let g = month_grid(&[], y, m, now(), Warsaw);
            assert_eq!((g.year, g.month), (2027, 1));
            assert_eq!(g.title, "Styczeń 2027");
        }
        assert_eq!(month_name(0), "styczeń");
    }

    #[test]
    fn all_day_without_end_on_spring_dst_is_one_day() {
        // 2027-03-28 has 23 h; local midnight = 2027-03-27T23:00Z.
        let e = all_day_no_end("s", utc(2027, 3, 27, 23, 0));
        let g = month_grid(std::slice::from_ref(&e), 2027, 3, now(), Warsaw);
        assert_eq!(keys_on(&g, 3, 28), ["s"]);
        assert!(keys_on(&g, 3, 29).is_empty());
        // 23:30 local on the 28th (CEST, 21:30Z): still upcoming; 00:30 local on 29th: past.
        let v = list_view(std::slice::from_ref(&e), utc(2027, 3, 28, 21, 30), Warsaw);
        assert_eq!((v.upcoming.len(), v.past.len()), (1, 0));
        let v = list_view(std::slice::from_ref(&e), utc(2027, 3, 28, 22, 30), Warsaw);
        assert_eq!((v.upcoming.len(), v.past.len()), (0, 1));
    }

    #[test]
    fn all_day_without_end_on_autumn_dst_is_one_day() {
        // 2027-10-31 has 25 h; local midnight = 2027-10-30T22:00Z.
        let e = all_day_no_end("a", utc(2027, 10, 30, 22, 0));
        let g = month_grid(std::slice::from_ref(&e), 2027, 10, now(), Warsaw);
        assert_eq!(keys_on(&g, 10, 31), ["a"]);
        let g = month_grid(std::slice::from_ref(&e), 2027, 11, now(), Warsaw);
        assert!(keys_on(&g, 11, 1).is_empty());
        // 23:30 local on the 31st (CET, 22:30Z): still upcoming; 00:30 local on 1.11: past.
        let v = list_view(std::slice::from_ref(&e), utc(2027, 10, 31, 22, 30), Warsaw);
        assert_eq!((v.upcoming.len(), v.past.len()), (1, 0));
        let v = list_view(std::slice::from_ref(&e), utc(2027, 10, 31, 23, 30), Warsaw);
        assert_eq!((v.upcoming.len(), v.past.len()), (0, 1));
    }

    #[test]
    fn past_ties_keep_title_order() {
        let es = vec![
            entry("b", utc(2027, 1, 5, 8, 0)),
            entry("a", utc(2027, 1, 5, 8, 0)),
        ];
        let v = list_view(&es, now(), Warsaw);
        let t: Vec<&str> = v.past.iter().map(|e| e.title.as_str()).collect();
        assert_eq!(t, ["a", "b"]);
    }

    #[test]
    fn month_grid_february_2027_has_four_weeks() {
        let g = month_grid(&[], 2027, 2, now(), Warsaw);
        assert_eq!(g.weeks.len(), 4);
        assert_eq!(
            g.weeks[0][0].date,
            NaiveDate::from_ymd_opt(2027, 2, 1).unwrap()
        );
        assert!(g.weeks.iter().flatten().all(|d| d.in_month));
    }

    // --- groups and month counters ---

    fn titles(v: &[Entry]) -> Vec<&str> {
        v.iter().map(|e| e.title.as_str()).collect()
    }

    #[test]
    fn merge_uses_override_before_title() {
        use crate::groups::GroupRange;
        use crate::model::GroupOverride;
        let t = utc(2027, 2, 1, 8, 0);
        let g = [
            gev("a", None, "SO 1 (GRUPY 5-8)", t),
            gev("b", None, "SO 1 (GRUPY 1-4)", t),
        ];
        let o = [GroupOverride {
            google_uid: "a".into(),
            groups: None,
        }];
        let out = merge(&g, &[extra(1, "Lab gr. 2", t)], &[], &o);
        let by = |title: &str| out.iter().find(|e| e.title == title).unwrap().groups;
        assert_eq!(by("SO 1 (GRUPY 5-8)"), None);
        assert_eq!(by("SO 1 (GRUPY 1-4)"), Some(GroupRange { from: 1, to: 4 }));
        assert_eq!(by("Lab gr. 2"), Some(GroupRange { from: 2, to: 2 }));
    }

    #[test]
    fn filter_group_keeps_ungrouped() {
        let t = utc(2027, 2, 1, 8, 0);
        let es = merge(
            &[
                gev("n", None, "Wszyscy", t),
                gev("a", None, "SO (GRUPY 1-4)", t),
                gev("b", None, "SO (GRUPY 5-8)", t),
            ],
            &[],
            &[],
            &[],
        );
        assert_eq!(titles(&filter_group(es.clone(), None)).len(), 3);
        assert_eq!(
            titles(&filter_group(es.clone(), Some(6))),
            ["SO (GRUPY 5-8)", "Wszyscy"]
        );
        assert_eq!(titles(&filter_group(es, Some(9))), ["Wszyscy"]);
    }

    #[test]
    fn month_counters() {
        let tz = Warsaw;
        let es = merge(
            &[
                gev("past", None, "Minione", utc(2027, 1, 5, 8, 0)),
                gev("f1", None, "Luty 1 (gr. 3)", utc(2027, 2, 3, 8, 0)),
                gev("f2", None, "Luty 2 (GRUPY 2-9)", utc(2027, 2, 20, 8, 0)),
                gev("j", None, "Styczeń", utc(2027, 1, 20, 8, 0)),
            ],
            &[],
            &[],
            &[],
        );
        assert_eq!(count_in_month(&es, 2027, 2, tz), 2);
        assert_eq!(count_in_month(&es, 2027, 3, tz), 0);
        assert!(has_upcoming_in_month(&es, 2027, 1, now(), tz));
        let only_past = merge(&[gev("p", None, "P", utc(2027, 1, 5, 8, 0))], &[], &[], &[]);
        assert!(!has_upcoming_in_month(&only_past, 2027, 1, now(), tz));
        assert_eq!(next_upcoming(&es, now()).unwrap().title, "Styczeń");
        // An entry already running (started before now) is not "next".
        let mut running = gev("r", None, "Trwa", utc(2027, 1, 8, 8, 0));
        running.ends_at = Some(utc(2027, 1, 12, 8, 0));
        let es2 = merge(
            &[running, gev("f", None, "Potem", utc(2027, 2, 1, 8, 0))],
            &[],
            &[],
            &[],
        );
        assert_eq!(next_upcoming(&es2, now()).unwrap().title, "Potem");
        assert_eq!(max_group(&es, now(), tz), Some(9));
        let past_grouped = merge(
            &[gev("p", None, "P (GRUPA 12)", utc(2027, 1, 5, 8, 0))],
            &[],
            &[],
            &[],
        );
        assert_eq!(max_group(&past_grouped, now(), tz), None);
    }

    #[test]
    fn genitive_day() {
        assert_eq!(
            day_genitive(NaiveDate::from_ymd_opt(2027, 1, 20).unwrap()),
            "20 stycznia"
        );
        assert_eq!(
            day_genitive(NaiveDate::from_ymd_opt(2027, 2, 1).unwrap()),
            "1 lutego"
        );
    }
}
