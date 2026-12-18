//! `terminy admin ...`: CLI for the class rep's own data. Human output in Polish.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Days, LocalResult, NaiveDate, NaiveTime, TimeZone, Utc};
use chrono_tz::Tz;
use clap::{Args, Subcommand};
use serde::Serialize;

use crate::agenda::{self, Entry};
use crate::config::Config;
use crate::groups::{GroupRange, GroupsSource};
use crate::model::{
    Announcement, GoogleEvent, GroupOverride, Level, Link, NewAnnouncement, NewExtraEvent, Note,
};
use crate::store::{Db, StoreError};
use crate::sync::{Metrics, SyncOutcome, Syncer};

#[derive(Debug, thiserror::Error)]
pub enum CliError {
    /// Bad user input: exit code 2.
    #[error("{0}")]
    Invalid(String),
    /// Missing record: exit code 3.
    #[error(transparent)]
    NotFound(StoreError),
    /// Anything else: exit code 1.
    #[error("{0:#}")]
    Other(anyhow::Error),
}

impl CliError {
    pub fn exit_code(&self) -> u8 {
        match self {
            CliError::Invalid(_) => 2,
            CliError::NotFound(_) => 3,
            CliError::Other(_) => 1,
        }
    }
}

impl From<StoreError> for CliError {
    fn from(e: StoreError) -> Self {
        match e {
            StoreError::NotFound(..) => CliError::NotFound(e),
            other => CliError::Other(other.into()),
        }
    }
}

fn invalid<T>(msg: impl Into<String>) -> Result<T, CliError> {
    Err(CliError::Invalid(msg.into()))
}

type Res<T> = Result<T, CliError>;

#[derive(Subcommand, Debug)]
pub enum AdminCmd {
    /// Show upcoming entries, notes, announcements and links
    List {
        /// Include past entries
        #[arg(long)]
        all: bool,
        #[arg(long)]
        json: bool,
    },
    /// Show Google events (to find the UID for a note)
    Google {
        /// Only events from this date (YYYY-MM-DD), default today
        #[arg(long)]
        from: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Notes attached to Google events
    #[command(subcommand)]
    Note(NoteCmd),
    /// Override the student groups of a Google event (default: parsed from its title)
    #[command(subcommand)]
    Group(GroupCmd),
    /// Own events
    #[command(subcommand)]
    Event(EventCmd),
    /// Announcements shown at the top of the page
    #[command(subcommand)]
    Announce(AnnounceCmd),
    /// Useful links
    #[command(subcommand)]
    Link(LinkCmd),
    /// Fetch the Google feed now (needs ICS_URL)
    Sync {
        /// Accept an empty feed even when events are stored (clears all Google events)
        #[arg(long)]
        allow_empty: bool,
    },
    /// Write a consistent copy of the database
    Backup { path: PathBuf },
}

#[derive(Subcommand, Debug)]
pub enum GroupCmd {
    /// Groups: a number, a range a-b, or "all" (for everyone despite the title)
    Set { uid: String, groups: String },
    /// Drop the override; groups come from the title again
    Rm { uid: String },
}

#[derive(Subcommand, Debug)]
pub enum NoteCmd {
    Add { uid: String, text: String },
    Edit { id: i64, text: String },
    Rm { id: i64 },
}

#[derive(Args, Debug)]
pub struct EventAdd {
    #[arg(long)]
    title: String,
    /// YYYY-MM-DD (Warsaw time)
    #[arg(long)]
    date: String,
    /// HH:MM; without it the event is all-day
    #[arg(long)]
    time: Option<String>,
    #[arg(long)]
    end_date: Option<String>,
    #[arg(long)]
    end_time: Option<String>,
    #[arg(long)]
    place: Option<String>,
    #[arg(long)]
    desc: Option<String>,
}

#[derive(Args, Debug)]
pub struct EventEdit {
    id: i64,
    #[arg(long)]
    title: Option<String>,
    #[arg(long)]
    date: Option<String>,
    #[arg(long)]
    time: Option<String>,
    #[arg(long)]
    end_date: Option<String>,
    #[arg(long)]
    end_time: Option<String>,
    #[arg(long)]
    place: Option<String>,
    #[arg(long)]
    desc: Option<String>,
}

#[derive(Subcommand, Debug)]
pub enum EventCmd {
    Add(EventAdd),
    Edit(EventEdit),
    Rm { id: i64 },
}

#[derive(Subcommand, Debug)]
pub enum AnnounceCmd {
    Add {
        text: String,
        /// info or warning
        #[arg(long, default_value = "info")]
        level: String,
        /// First day shown (YYYY-MM-DD)
        #[arg(long)]
        from: Option<String>,
        /// Last day shown, inclusive (YYYY-MM-DD)
        #[arg(long)]
        until: Option<String>,
    },
    Edit {
        id: i64,
        text: Option<String>,
        #[arg(long)]
        level: Option<String>,
        #[arg(long)]
        from: Option<String>,
        #[arg(long)]
        until: Option<String>,
    },
    Rm {
        id: i64,
    },
}

#[derive(Subcommand, Debug)]
pub enum LinkCmd {
    Add {
        label: String,
        url: String,
        #[arg(long)]
        position: Option<i64>,
    },
    Edit {
        id: i64,
        #[arg(long)]
        label: Option<String>,
        #[arg(long)]
        url: Option<String>,
        #[arg(long)]
        position: Option<i64>,
    },
    Rm {
        id: i64,
    },
}

// --- time helpers ---

fn parse_date(s: &str) -> Res<NaiveDate> {
    NaiveDate::parse_from_str(s, "%Y-%m-%d")
        .or_else(|_| invalid(format!("Zła data {s:?}, oczekiwany format YYYY-MM-DD")))
}

fn parse_time(s: &str) -> Res<NaiveTime> {
    NaiveTime::parse_from_str(s, "%H:%M")
        .or_else(|_| invalid(format!("Zła godzina {s:?}, oczekiwany format HH:MM")))
}

fn opt_date(s: &Option<String>) -> Res<Option<NaiveDate>> {
    s.as_deref().map(parse_date).transpose()
}

fn opt_time(s: &Option<String>) -> Res<Option<NaiveTime>> {
    s.as_deref().map(parse_time).transpose()
}

fn to_utc(d: NaiveDate, t: NaiveTime, tz: Tz) -> Res<DateTime<Utc>> {
    match tz.from_local_datetime(&d.and_time(t)) {
        LocalResult::Single(x) => Ok(x.to_utc()),
        // Autumn repeated hour: take the earlier (summer time) instance, like `.earliest()`.
        LocalResult::Ambiguous(first, _) => Ok(first.to_utc()),
        LocalResult::None => invalid(format!("Godzina {d} {t} nie istnieje (zmiana czasu)")),
    }
}

/// Midnight after the given local day (exclusive end of that day).
fn end_of_day(d: NaiveDate, tz: Tz) -> Res<DateTime<Utc>> {
    let next = d
        .checked_add_days(Days::new(1))
        .ok_or_else(|| CliError::Invalid("Data poza zakresem".into()))?;
    to_utc(next, NaiveTime::MIN, tz)
}

fn compute_end(
    start_date: NaiveDate,
    all_day: bool,
    end_date: Option<NaiveDate>,
    end_time: Option<NaiveTime>,
    tz: Tz,
) -> Res<Option<DateTime<Utc>>> {
    match (all_day, end_date, end_time) {
        (_, None, None) => Ok(None),
        (true, _, Some(_)) => invalid("--end-time wymaga podania --time (termin całodniowy)"),
        (true, Some(ed), None) => end_of_day(ed, tz).map(Some),
        (false, Some(ed), Some(et)) => to_utc(ed, et, tz).map(Some),
        (false, None, Some(et)) => to_utc(start_date, et, tz).map(Some),
        (false, Some(_), None) => invalid("--end-date przy terminie z godziną wymaga --end-time"),
    }
}

fn check_order(start: DateTime<Utc>, end: Option<DateTime<Utc>>) -> Res<()> {
    match end {
        Some(e) if e <= start => invalid("Koniec terminu musi być po jego początku"),
        _ => Ok(()),
    }
}

fn validate_url(url: &str) -> Res<()> {
    let lower = url.to_ascii_lowercase();
    let ok = (lower.starts_with("http://") || lower.starts_with("https://"))
        && !url.chars().any(char::is_whitespace)
        && url.len() > lower.find("//").unwrap_or(0) + 2;
    if ok {
        Ok(())
    } else {
        invalid(format!(
            "Zły adres {url:?}: dozwolone tylko http:// i https://"
        ))
    }
}

fn parse_level(s: &str) -> Res<Level> {
    Level::parse(s).map_or_else(|| invalid("Poziom musi być info albo warning"), Ok)
}

// --- output ---

#[derive(Serialize)]
struct ListOut<'a> {
    entries: &'a [Entry],
    notes: &'a [Note],
    orphans: &'a [&'a Note],
    group_overrides: &'a [GroupOverride],
    orphan_overrides: &'a [&'a GroupOverride],
    announcements: &'a [Announcement],
    links: &'a [Link],
}

#[derive(Serialize)]
struct GoogleOut<'a> {
    #[serde(flatten)]
    event: &'a GoogleEvent,
    groups: Option<GroupRange>,
    groups_source: Option<GroupsSource>,
}

/// " gr. 5-8", " gr. 5-8 (ręcznie)", " wszyscy (ręcznie)" or "".
fn fmt_groups(groups: Option<GroupRange>, source: Option<GroupsSource>) -> String {
    let manual = if source == Some(GroupsSource::Override) {
        " (ręcznie)"
    } else {
        ""
    };
    match (groups, source) {
        (Some(g), _) => format!("  gr. {g}{manual}"),
        (None, Some(GroupsSource::Override)) => "  wszyscy (ręcznie)".to_string(),
        (None, _) => String::new(),
    }
}

fn print_json<T: Serialize>(v: &T) -> Res<()> {
    let s = serde_json::to_string_pretty(v).map_err(|e| CliError::Other(e.into()))?;
    println!("{s}");
    Ok(())
}

fn fmt_when(start: DateTime<Utc>, all_day: bool, tz: Tz) -> String {
    let l = start.with_timezone(&tz);
    if all_day {
        l.format("%Y-%m-%d (cały dzień)").to_string()
    } else {
        l.format("%Y-%m-%d %H:%M").to_string()
    }
}

fn fmt_opt_day(t: Option<DateTime<Utc>>, tz: Tz) -> String {
    t.map_or("-".into(), |t| {
        t.with_timezone(&tz).format("%Y-%m-%d %H:%M").to_string()
    })
}

// --- entry point ---

pub fn run(cmd: AdminCmd, cfg: &Config, now: DateTime<Utc>) -> Res<()> {
    let tz = cfg.tz;
    match cmd {
        AdminCmd::Sync { allow_empty } => return sync(cfg, now, allow_empty),
        AdminCmd::Backup { path } => {
            let db = Db::open(&cfg.database_path)?;
            db.backup_to(&path)?;
            println!("Kopia zapisana: {}", path.display());
            return Ok(());
        }
        _ => {}
    }
    let db = Db::open(&cfg.database_path)?;
    match cmd {
        AdminCmd::List { all, json } => list(&db, tz, now, all, json),
        AdminCmd::Google { from, json } => google(&db, tz, now, from, json),
        AdminCmd::Note(c) => note(&db, c),
        AdminCmd::Group(c) => group(&db, c),
        AdminCmd::Event(c) => event(&db, tz, c),
        AdminCmd::Announce(c) => announce(&db, tz, c),
        AdminCmd::Link(c) => link(&db, c),
        AdminCmd::Sync { .. } | AdminCmd::Backup { .. } => unreachable!(),
    }
}

fn local_midnight_utc(day: NaiveDate, tz: Tz) -> Res<DateTime<Utc>> {
    to_utc(day, NaiveTime::MIN, tz)
}

fn today_start(now: DateTime<Utc>, tz: Tz) -> Res<DateTime<Utc>> {
    local_midnight_utc(now.with_timezone(&tz).date_naive(), tz)
}

fn list(db: &Db, tz: Tz, now: DateTime<Utc>, all: bool, json: bool) -> Res<()> {
    let google = db.google_events()?;
    let extras = db.extra_events()?;
    let notes = db.notes()?;
    let announcements = db.announcements()?;
    let links = db.links()?;
    let overrides = db.group_overrides()?;
    let mut entries = agenda::merge(&google, &extras, &notes, &overrides);
    if !all {
        let from = today_start(now, tz)?;
        entries.retain(|e| e.effective_end(tz) > from);
    }
    let orphans = agenda::orphan_notes(&notes, &google);
    let orphan_overrides = agenda::orphan_overrides(&overrides, &google);
    if json {
        return print_json(&ListOut {
            entries: &entries,
            notes: &notes,
            orphans: &orphans,
            group_overrides: &overrides,
            orphan_overrides: &orphan_overrides,
            announcements: &announcements,
            links: &links,
        });
    }

    println!("Terminy ({}):", entries.len());
    for e in &entries {
        let place = e
            .location
            .as_deref()
            .map_or(String::new(), |l| format!(" @ {l}"));
        println!(
            "  {}  {}{}{}  [{}]",
            fmt_when(e.starts_at, e.all_day, tz),
            e.title,
            place,
            fmt_groups(e.groups, e.groups_source),
            e.key
        );
    }
    println!("Dopiski ({}):", notes.len());
    for n in &notes {
        let marker = if orphans.iter().any(|o| o.id == n.id) {
            " [osierocony]"
        } else {
            ""
        };
        println!("  #{} {}: {}{}", n.id, n.google_uid, n.text, marker);
    }
    println!("Grupy ustawione ręcznie ({}):", overrides.len());
    for o in &overrides {
        let marker = if orphan_overrides
            .iter()
            .any(|x| x.google_uid == o.google_uid)
        {
            " [osierocony]"
        } else {
            ""
        };
        let groups = o
            .groups
            .map_or_else(|| "wszyscy".to_string(), |g| g.to_string());
        println!("  {}: {}{}", o.google_uid, groups, marker);
    }
    println!("Ogłoszenia ({}):", announcements.len());
    for a in &announcements {
        println!(
            "  #{} [{}] {} (od {} do {})",
            a.id,
            a.data.level.as_str(),
            a.data.text,
            fmt_opt_day(a.data.starts_at, tz),
            fmt_opt_day(a.data.ends_at, tz)
        );
    }
    println!("Linki ({}):", links.len());
    for l in &links {
        println!("  #{} [{}] {} -> {}", l.id, l.position, l.label, l.url);
    }
    Ok(())
}

fn google(db: &Db, tz: Tz, now: DateTime<Utc>, from: Option<String>, json: bool) -> Res<()> {
    let from = match opt_date(&from)? {
        Some(d) => local_midnight_utc(d, tz)?,
        None => today_start(now, tz)?,
    };
    let mut events: Vec<GoogleEvent> = db
        .google_events()?
        .into_iter()
        .filter(|e| agenda::effective_end(e.starts_at, e.ends_at, e.all_day, tz) > from)
        .collect();
    events.sort_by_key(|e| e.starts_at);
    let overrides = db.group_overrides()?;
    let out: Vec<GoogleOut> = events
        .iter()
        .map(|event| {
            let (groups, groups_source) = agenda::effective_groups(event, &overrides);
            GoogleOut {
                event,
                groups,
                groups_source,
            }
        })
        .collect();
    if json {
        return print_json(&out);
    }
    if events.is_empty() {
        println!("Brak terminów z Google od wskazanej daty.");
    }
    for GoogleOut {
        event: e,
        groups,
        groups_source,
    } in &out
    {
        let rec = e
            .recurrence_id
            .as_deref()
            .map_or(String::new(), |r| format!("#{r}"));
        println!(
            "{}  {}{}  uid: {}{}",
            fmt_when(e.starts_at, e.all_day, tz),
            e.title,
            fmt_groups(*groups, *groups_source),
            e.uid,
            rec
        );
    }
    Ok(())
}

fn group(db: &Db, c: GroupCmd) -> Res<()> {
    match c {
        GroupCmd::Set { uid, groups } => {
            if !db.google_events()?.iter().any(|g| g.uid == uid) {
                return invalid(format!(
                    "Nie ma terminu z Google o UID {uid:?}. Sprawdź UID: terminy admin google"
                ));
            }
            let parsed = if groups == "all" {
                None
            } else {
                match GroupRange::parse_spec(&groups) {
                    Some(g) => Some(g),
                    None => return invalid("Grupy: liczba, zakres a-b albo all"),
                }
            };
            db.set_group_override(&uid, parsed)?;
            println!("Ustawiono grupy dla {uid}: {groups}");
        }
        GroupCmd::Rm { uid } => {
            if !db.delete_group_override(&uid)? {
                return invalid(format!("Brak nadpisania grup dla UID {uid:?}"));
            }
            println!("Usunięto nadpisanie grup dla {uid}");
        }
    }
    Ok(())
}

fn note(db: &Db, c: NoteCmd) -> Res<()> {
    match c {
        NoteCmd::Add { uid, text } => {
            if !db.google_events()?.iter().any(|g| g.uid == uid) {
                return invalid(format!(
                    "Nie ma terminu z Google o UID {uid:?}. Sprawdź UID: terminy admin google"
                ));
            }
            let id = db.add_note(&uid, &text)?;
            println!("Dodano dopisek #{id}");
        }
        NoteCmd::Edit { id, text } => {
            db.update_note(id, &text)?;
            println!("Zmieniono dopisek #{id}");
        }
        NoteCmd::Rm { id } => {
            db.delete_note(id)?;
            println!("Usunięto dopisek #{id}");
        }
    }
    Ok(())
}

fn event(db: &Db, tz: Tz, c: EventCmd) -> Res<()> {
    match c {
        EventCmd::Add(a) => {
            let date = parse_date(&a.date)?;
            let time = opt_time(&a.time)?;
            let all_day = time.is_none();
            let starts_at = to_utc(date, time.unwrap_or(NaiveTime::MIN), tz)?;
            let ends_at = compute_end(
                date,
                all_day,
                opt_date(&a.end_date)?,
                opt_time(&a.end_time)?,
                tz,
            )?;
            check_order(starts_at, ends_at)?;
            let id = db.add_extra_event(&NewExtraEvent {
                title: a.title,
                starts_at,
                ends_at,
                all_day,
                location: a.place,
                description: a.desc,
            })?;
            println!("Dodano termin #{id}");
        }
        EventCmd::Edit(a) => {
            let cur = db
                .extra_events()?
                .into_iter()
                .find(|e| e.id == a.id)
                .ok_or(StoreError::NotFound("termin", a.id))?
                .data;
            let cur_start = cur.starts_at.with_timezone(&tz);
            let date = opt_date(&a.date)?.unwrap_or_else(|| cur_start.date_naive());
            let time = match opt_time(&a.time)? {
                Some(t) => Some(t),
                None if cur.all_day => None,
                None => Some(cur_start.time()),
            };
            let all_day = time.is_none();
            let starts_at = to_utc(date, time.unwrap_or(NaiveTime::MIN), tz)?;
            let (end_date, end_time) = (opt_date(&a.end_date)?, opt_time(&a.end_time)?);
            let old_date = cur_start.date_naive();
            let delta = (date - old_date).num_days();
            let cur_end = cur.ends_at.map(|e| e.with_timezone(&tz));
            // Last local day covered by the old end (all-day ends are exclusive).
            let cur_end_date = cur_end.and_then(|e| {
                if cur.all_day {
                    e.date_naive().checked_sub_days(Days::new(1))
                } else {
                    Some(e.date_naive())
                }
            });
            let shift = |d: NaiveDate| -> Res<NaiveDate> {
                d.checked_add_signed(chrono::Duration::days(delta))
                    .ok_or_else(|| CliError::Invalid("Data poza zakresem".into()))
            };
            let ends_at = if end_date.is_some() || end_time.is_some() {
                let cur_end_time = cur_end.filter(|_| !cur.all_day).map(|e| e.time());
                let eff_end_date = match (end_date, cur_end_date) {
                    (Some(d), _) => Some(d),
                    // Timed with `--end-time` alone: same day as the new start.
                    (None, Some(_)) if !all_day => Some(date),
                    // Otherwise keep the old span: move the end with the start.
                    (None, Some(ced)) => Some(shift(ced)?),
                    (None, None) => None,
                };
                compute_end(date, all_day, eff_end_date, end_time.or(cur_end_time), tz)?
            } else if delta != 0 {
                // Only the date moved: keep the duration in calendar days and the end wall time.
                match cur_end {
                    Some(e) => Some(to_utc(shift(e.date_naive())?, e.time(), tz)?),
                    None => None,
                }
            } else {
                cur.ends_at
            };
            check_order(starts_at, ends_at)?;
            db.update_extra_event(
                a.id,
                &NewExtraEvent {
                    title: a.title.unwrap_or(cur.title),
                    starts_at,
                    ends_at,
                    all_day,
                    location: a.place.or(cur.location),
                    description: a.desc.or(cur.description),
                },
            )?;
            println!("Zmieniono termin #{}", a.id);
        }
        EventCmd::Rm { id } => {
            db.delete_extra_event(id)?;
            println!("Usunięto termin #{id}");
        }
    }
    Ok(())
}

fn announce(db: &Db, tz: Tz, c: AnnounceCmd) -> Res<()> {
    match c {
        AnnounceCmd::Add {
            text,
            level,
            from,
            until,
        } => {
            let level = parse_level(&level)?;
            let starts_at = opt_date(&from)?
                .map(|d| local_midnight_utc(d, tz))
                .transpose()?;
            let ends_at = opt_date(&until)?.map(|d| end_of_day(d, tz)).transpose()?;
            check_order(starts_at.unwrap_or(DateTime::<Utc>::MIN_UTC), ends_at)?;
            let id = db.add_announcement(&NewAnnouncement {
                text,
                level,
                starts_at,
                ends_at,
            })?;
            println!("Dodano ogłoszenie #{id}");
        }
        AnnounceCmd::Edit {
            id,
            text,
            level,
            from,
            until,
        } => {
            let cur = db
                .announcements()?
                .into_iter()
                .find(|a| a.id == id)
                .ok_or(StoreError::NotFound("ogłoszenie", id))?
                .data;
            let level = match level {
                Some(l) => parse_level(&l)?,
                None => cur.level,
            };
            let starts_at = match opt_date(&from)? {
                Some(d) => Some(local_midnight_utc(d, tz)?),
                None => cur.starts_at,
            };
            let ends_at = match opt_date(&until)? {
                Some(d) => Some(end_of_day(d, tz)?),
                None => cur.ends_at,
            };
            check_order(starts_at.unwrap_or(DateTime::<Utc>::MIN_UTC), ends_at)?;
            db.update_announcement(
                id,
                &NewAnnouncement {
                    text: text.unwrap_or(cur.text),
                    level,
                    starts_at,
                    ends_at,
                },
            )?;
            println!("Zmieniono ogłoszenie #{id}");
        }
        AnnounceCmd::Rm { id } => {
            db.delete_announcement(id)?;
            println!("Usunięto ogłoszenie #{id}");
        }
    }
    Ok(())
}

fn link(db: &Db, c: LinkCmd) -> Res<()> {
    match c {
        LinkCmd::Add {
            label,
            url,
            position,
        } => {
            validate_url(&url)?;
            let position = match position {
                Some(p) => p,
                None => db
                    .links()?
                    .iter()
                    .map(|l| l.position)
                    .max()
                    .map_or(0, |m| m + 1),
            };
            let id = db.add_link(&label, &url, position)?;
            println!("Dodano link #{id}");
        }
        LinkCmd::Edit {
            id,
            label,
            url,
            position,
        } => {
            let cur = db
                .links()?
                .into_iter()
                .find(|l| l.id == id)
                .ok_or(StoreError::NotFound("link", id))?;
            if let Some(u) = &url {
                validate_url(u)?;
            }
            db.update_link(
                id,
                &label.unwrap_or(cur.label),
                &url.unwrap_or(cur.url),
                position.unwrap_or(cur.position),
            )?;
            println!("Zmieniono link #{id}");
        }
        LinkCmd::Rm { id } => {
            db.delete_link(id)?;
            println!("Usunięto link #{id}");
        }
    }
    Ok(())
}

fn sync(cfg: &Config, now: DateTime<Utc>, allow_empty: bool) -> Res<()> {
    let Some(url) = cfg.ics_url.clone() else {
        return invalid("Brak ICS_URL: ustaw adres kanału iCal, żeby zsynchronizować");
    };
    let db = Arc::new(Mutex::new(Db::open(&cfg.database_path)?));
    let syncer =
        Syncer::new(url, db, Arc::new(Metrics::default()), cfg.tz).allow_empty(allow_empty);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| CliError::Other(e.into()))?;
    match rt.block_on(syncer.sync_once(now)) {
        Ok(SyncOutcome::Updated { events, skipped }) => {
            println!("Zsynchronizowano: {events} terminów (pominięto: {skipped})");
        }
        Ok(SyncOutcome::NotModified) => println!("Bez zmian w kanale Google"),
        Err(e) => {
            return Err(CliError::Other(
                e.context("synchronizacja nie powiodła się"),
            ));
        }
    }
    Ok(())
}
