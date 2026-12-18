//! HTTP server: router, handlers, headers and metrics. Read-only: no route writes.

use std::fmt::Write as _;
use std::sync::atomic::Ordering;
use std::sync::{Arc, LazyLock, MutexGuard};

use askama::Template;
use axum::Router;
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use chrono::{DateTime, Datelike, Duration, NaiveDate, Utc};
use chrono_tz::Tz;
use tower_http::set_header::SetResponseHeaderLayer;

use crate::agenda::{self, Entry, Source};
use crate::config::Config;
use crate::model::{Announcement, ExtraEvent, GoogleEvent, GroupOverride, Link, Note, SyncState};
use crate::store::{Db, SharedDb};
use crate::sync;

pub type Clock = Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>;

#[derive(Clone)]
pub struct AppState {
    pub db: SharedDb,
    pub cfg: Arc<Config>,
    pub metrics: Arc<sync::Metrics>,
    pub clock: Clock,
}

const CSP: &str = "default-src 'self'; style-src 'self'; img-src 'self'; script-src 'none'; frame-ancestors 'none'";
const CSS: &str = include_str!("../static/style.css");
const VIEW_COOKIE_MAX_AGE: u32 = 31_536_000;
const STALE_AFTER_HOURS: i64 = 1;
const DAYS: [&str; 7] = ["pn", "wt", "śr", "cz", "pt", "sb", "nd"];

/// File name of the stylesheet, with an 8-hex-digit FNV-1a hash of its content.
static CSS_FILE: LazyLock<String> = LazyLock::new(|| {
    let hash = CSS.bytes().fold(0x811c_9dc5_u32, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
    });
    format!("style.{hash:08x}.css")
});

pub fn router(state: AppState) -> Router {
    let headers = [
        (header::CONTENT_SECURITY_POLICY, CSP),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "no-referrer"),
    ];
    let mut app = Router::new()
        .route("/", get(index))
        .route("/calendar.ics", get(calendar_ics))
        .route("/healthz", get(healthz))
        .route("/metrics", get(metrics))
        .route("/static/{file}", get(static_file))
        .fallback(not_found)
        .with_state(state);
    for (name, value) in headers {
        app = app.layer(SetResponseHeaderLayer::overriding(
            name,
            HeaderValue::from_static(value),
        ));
    }
    app
}

// --- data access ---

struct Snapshot {
    google: Vec<GoogleEvent>,
    extras: Vec<ExtraEvent>,
    notes: Vec<Note>,
    overrides: Vec<GroupOverride>,
    announcements: Vec<Announcement>,
    links: Vec<Link>,
    sync: SyncState,
}

fn lock(db: &SharedDb) -> MutexGuard<'_, Db> {
    // A panic elsewhere must not take the read-only site down.
    db.lock().unwrap_or_else(|e| e.into_inner())
}

/// Reads everything in one short critical section; the guard never outlives this call.
fn snapshot(db: &SharedDb) -> Result<Snapshot, Response> {
    let db = lock(db);
    let read = || -> crate::store::Result<Snapshot> {
        Ok(Snapshot {
            google: db.google_events()?,
            extras: db.extra_events()?,
            notes: db.notes()?,
            overrides: db.group_overrides()?,
            announcements: db.announcements()?,
            links: db.links()?,
            sync: db.sync_state()?,
        })
    };
    read().map_err(|e| {
        tracing::error!(error = %e, "database read failed");
        (StatusCode::INTERNAL_SERVER_ERROR, "Błąd bazy danych").into_response()
    })
}

// --- index ---

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    List,
    Month,
}

impl View {
    fn parse(s: &str) -> Option<View> {
        match s {
            "list" => Some(View::List),
            "month" => Some(View::Month),
            _ => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            View::List => "list",
            View::Month => "month",
        }
    }
}

fn query_param<'a>(query: Option<&'a str>, key: &str) -> Option<&'a str> {
    query?
        .split('&')
        .filter_map(|kv| kv.split_once('='))
        .find(|(k, _)| *k == key)
        .map(|(_, v)| v)
}

fn cookie_value<'a>(headers: &'a HeaderMap, key: &str) -> Option<&'a str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|c| c.trim().split_once('='))
        .find(|(k, _)| *k == key)
        .map(|(_, v)| v)
}

fn cookie_view(headers: &HeaderMap) -> Option<View> {
    cookie_value(headers, "view").and_then(View::parse)
}

/// Group number 1..=MAX_GROUP (digits only, no sign).
fn parse_group(s: &str) -> Option<u8> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse()
        .ok()
        .filter(|&g| (1..=crate::groups::MAX_GROUP).contains(&g))
}

fn cookie_group(headers: &HeaderMap) -> Option<u8> {
    cookie_value(headers, "group").and_then(parse_group)
}

/// `?group=` value: a group, or `all` to clear the choice.
enum GroupParam {
    All,
    One(u8),
}

fn group_param(query: Option<&str>) -> Option<GroupParam> {
    match query_param(query, "group")? {
        "all" => Some(GroupParam::All),
        s => parse_group(s).map(GroupParam::One),
    }
}

struct GroupChip {
    n: u8,
    active: bool,
}

/// Strict `YYYY-MM`; anything else is ignored.
fn parse_month(s: &str) -> Option<(i32, u32)> {
    let (y, m) = s.split_once('-')?;
    let digits = |p: &str, n: usize| p.len() == n && p.bytes().all(|b| b.is_ascii_digit());
    if !digits(y, 4) || !digits(m, 2) {
        return None;
    }
    let (y, m) = (y.parse().ok()?, m.parse().ok()?);
    (1..=12).contains(&m).then_some((y, m))
}

struct EntryView {
    title: String,
    extra: bool,
    iso_date: String,
    dow: &'static str,
    day: u32,
    meta: String,
    desc: String,
    notes: Vec<String>,
}

struct GroupView {
    label: String,
    entries: Vec<EntryView>,
}

struct DayView {
    num: u32,
    in_month: bool,
    today: bool,
    entries: Vec<EntryView>,
}

struct MonthView {
    title: String,
    prev: String,
    next: String,
    weeks: Vec<Vec<DayView>>,
    /// Entries in the next month (after the group filter); 0 = no badge.
    next_count: usize,
    /// aria-label of the "next" button.
    next_label: String,
    empty_hint: Option<EmptyHint>,
    /// Entries starting in this month, for the narrow-screen list.
    entries: Vec<EntryView>,
}

/// Shown when the current month has nothing left: link to the next entry's month.
struct EmptyHint {
    /// "20 lutego"
    date: String,
    /// "YYYY-MM"
    month: String,
}

/// "1 termin", "2 terminy", "5 terminów", "12 terminów", "22 terminy".
fn terms(n: usize) -> String {
    let word = match (n % 10, n % 100) {
        _ if n == 1 => "termin",
        (2..=4, r) if !(12..=14).contains(&r) => "terminy",
        _ => "terminów",
    };
    format!("{n} {word}")
}

struct BannerView {
    text: String,
    level: &'static str,
}

struct LinkView {
    label: String,
    url: String,
}

#[derive(Template)]
#[template(path = "index.html")]
struct IndexPage {
    title: String,
    css: String,
    /// No cookie: both views are sent and CSS picks one by width.
    both: bool,
    show_list: bool,
    show_month: bool,
    banners: Vec<BannerView>,
    upcoming: Vec<GroupView>,
    past: Vec<EntryView>,
    month: MonthView,
    days: [&'static str; 7],
    webcal: String,
    feed_url: String,
    links: Vec<LinkView>,
    updated: String,
    stale: bool,
    /// "" or "&month=YYYY-MM" (a validated month from the URL), kept by the view switch.
    month_q: String,
    /// Selected group, if any.
    group: Option<u8>,
    /// Empty = no selector.
    groups: Vec<GroupChip>,
}

/// Last local calendar day the entry covers (ends are exclusive).
fn last_day(e: &Entry, tz: Tz) -> NaiveDate {
    let start = e.starts_at.with_timezone(&tz).date_naive();
    match e.ends_at {
        Some(end) if end > e.starts_at => {
            let end = end.with_timezone(&tz);
            let d = if e.all_day || end.time() == chrono::NaiveTime::MIN {
                end.date_naive() - Duration::days(1)
            } else {
                end.date_naive()
            };
            d.max(start)
        }
        _ => start,
    }
}

fn entry_view(e: &Entry, now: DateTime<Utc>, tz: Tz, past: bool) -> EntryView {
    let local = e.starts_at.with_timezone(&tz);
    let date = local.date_naive();
    let mut meta: Vec<String> = Vec::new();
    if past {
        meta.push(date.format("%d.%m.%Y").to_string());
    }
    meta.push(if e.all_day {
        "cały dzień".to_string()
    } else {
        local.format("%H:%M").to_string()
    });
    let end = last_day(e, tz);
    if end > date {
        meta.push(format!("do {}", end.format("%d.%m")));
    }
    if let Some(loc) = e.location.as_deref().filter(|l| !l.trim().is_empty()) {
        meta.push(loc.trim().to_string());
    }
    if !past && let Some(c) = agenda::countdown(e.starts_at, now, tz) {
        meta.push(c);
    }
    EntryView {
        title: e.title.clone(),
        extra: e.source == Source::Extra,
        iso_date: date.format("%Y-%m-%d").to_string(),
        dow: DAYS[date.weekday().num_days_from_monday() as usize],
        day: date.day(),
        meta: meta.join(" · "),
        desc: e
            .description
            .as_deref()
            .map(str::trim)
            .unwrap_or_default()
            .to_string(),
        notes: e.notes.clone(),
    }
}

/// `https://host/path` → `host/path` (no trailing slash; Config trims it).
fn public_authority(cfg: &Config) -> &str {
    cfg.public_url
        .split_once("://")
        .map_or(cfg.public_url.as_str(), |(_, rest)| rest)
}

fn is_safe_url(url: &str) -> bool {
    let lower = url.trim_start().to_ascii_lowercase();
    ["https://", "http://", "mailto:"]
        .iter()
        .any(|p| lower.starts_with(p))
}

fn html_response(body: String, cache: &'static str, vary_cookie: bool) -> Response {
    let mut resp = (
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, cache),
        ],
        body,
    )
        .into_response();
    if vary_cookie {
        resp.headers_mut()
            .insert(header::VARY, HeaderValue::from_static("Cookie"));
    }
    resp
}

async fn index(
    State(st): State<AppState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> Response {
    let query = query.as_deref();
    let mut cookies: Vec<String> = Vec::new();
    if let Some(view) = query_param(query, "view").and_then(View::parse) {
        cookies.push(format!(
            "view={}; Max-Age={VIEW_COOKIE_MAX_AGE}; Path=/; SameSite=Lax; HttpOnly",
            view.as_str()
        ));
    }
    match group_param(query) {
        Some(GroupParam::One(g)) => cookies.push(format!(
            "group={g}; Max-Age={VIEW_COOKIE_MAX_AGE}; Path=/; SameSite=Lax; HttpOnly"
        )),
        Some(GroupParam::All) => {
            cookies.push("group=; Max-Age=0; Path=/; SameSite=Lax; HttpOnly".to_string())
        }
        None => {}
    }
    if !cookies.is_empty() {
        // Only a validated month is echoed back, so the target stays a fixed-shape local path.
        let location = match query_param(query, "month").and_then(parse_month) {
            Some((y, m)) => format!("/?month={y:04}-{m:02}"),
            None => "/".to_string(),
        };
        let mut resp = (StatusCode::SEE_OTHER, [(header::LOCATION, location)]).into_response();
        for c in cookies {
            if let Ok(v) = HeaderValue::from_str(&c) {
                resp.headers_mut().append(header::SET_COOKIE, v);
            }
        }
        return resp;
    }

    let now = (st.clock)();
    let tz = st.cfg.tz;
    let data = match snapshot(&st.db) {
        Ok(d) => d,
        Err(resp) => return resp,
    };

    let all = agenda::merge(&data.google, &data.extras, &data.notes, &data.overrides);
    let group = cookie_group(&headers);
    let top = agenda::max_group(&all, now, tz).max(group);
    let groups = (1..=top.unwrap_or(0))
        .map(|n| GroupChip {
            n,
            active: group == Some(n),
        })
        .collect();
    let entries = agenda::filter_group(all, group);
    let list = agenda::list_view(&entries, now, tz);
    let today = now.with_timezone(&tz).date_naive();
    let month_arg = query_param(query, "month").and_then(parse_month);
    let (year, month) = month_arg.unwrap_or((today.year(), today.month()));
    let grid = agenda::month_grid(&entries, year, month, now, tz);
    let next_count =
        parse_month(&grid.next).map_or(0, |(y, m)| agenda::count_in_month(&entries, y, m, tz));
    let is_current = (grid.year, grid.month) == (today.year(), today.month());
    let empty_hint =
        if is_current && !agenda::has_upcoming_in_month(&entries, grid.year, grid.month, now, tz) {
            agenda::next_upcoming(&entries, now).map(|e| {
                let d = e.starts_at.with_timezone(&tz).date_naive();
                EmptyHint {
                    date: agenda::day_genitive(d),
                    month: format!("{:04}-{:02}", d.year(), d.month()),
                }
            })
        } else {
            None
        };
    let month_entries = agenda::entries_in_month(&entries, grid.year, grid.month, tz)
        .iter()
        .map(|e| entry_view(e, now, tz, e.effective_end(tz) <= now))
        .collect();

    let cookie = cookie_view(&headers);
    let stale = data
        .sync
        .last_success_at
        .is_none_or(|t| now - t > Duration::hours(STALE_AFTER_HOURS));
    let authority = public_authority(&st.cfg);
    let feed_q = group.map_or(String::new(), |g| format!("?group={g}"));

    let page = IndexPage {
        title: st.cfg.site_title.clone(),
        css: format!("/static/{}", *CSS_FILE),
        both: cookie.is_none(),
        show_list: cookie != Some(View::Month),
        show_month: cookie != Some(View::List),
        banners: agenda::active_announcements(&data.announcements, now)
            .into_iter()
            .map(|a| BannerView {
                text: a.data.text,
                level: a.data.level.as_str(),
            })
            .collect(),
        upcoming: list
            .upcoming
            .iter()
            .map(|g| GroupView {
                label: g.label.clone(),
                entries: g
                    .entries
                    .iter()
                    .map(|e| entry_view(e, now, tz, false))
                    .collect(),
            })
            .collect(),
        past: list
            .past
            .iter()
            .map(|e| entry_view(e, now, tz, true))
            .collect(),
        month: MonthView {
            title: grid.title.clone(),
            prev: grid.prev.clone(),
            next: grid.next.clone(),
            weeks: grid
                .weeks
                .iter()
                .map(|w| {
                    w.iter()
                        .map(|d| DayView {
                            num: d.date.day(),
                            in_month: d.in_month,
                            today: d.today,
                            entries: d
                                .entries
                                .iter()
                                .map(|e| entry_view(e, now, tz, false))
                                .collect(),
                        })
                        .collect()
                })
                .collect(),
            next_count,
            next_label: if next_count == 0 {
                "Następny miesiąc".to_string()
            } else {
                format!("Następny miesiąc, {}", terms(next_count))
            },
            empty_hint,
            entries: month_entries,
        },
        days: DAYS,
        webcal: format!("webcal://{authority}/calendar.ics{feed_q}"),
        feed_url: format!("{}/calendar.ics{feed_q}", st.cfg.public_url),
        links: data
            .links
            .into_iter()
            .filter(|l| is_safe_url(&l.url))
            .map(|l| LinkView {
                label: l.label,
                url: l.url,
            })
            .collect(),
        updated: data.sync.last_success_at.map_or_else(
            || "brak".to_string(),
            |t| t.with_timezone(&tz).format("%d.%m.%Y %H:%M").to_string(),
        ),
        stale,
        month_q: month_arg.map_or(String::new(), |(y, m)| format!("&month={y:04}-{m:02}")),
        group,
        groups,
    };
    match page.render() {
        Ok(html) => html_response(html, "max-age=60", true),
        Err(e) => {
            tracing::error!(error = %e, "template render failed");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

// --- other routes ---

async fn calendar_ics(State(st): State<AppState>, RawQuery(query): RawQuery) -> Response {
    let now = (st.clock)();
    let data = match snapshot(&st.db) {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    let group = match group_param(query.as_deref()) {
        Some(GroupParam::One(g)) => Some(g),
        _ => None,
    };
    let entries = agenda::filter_group(
        agenda::merge(&data.google, &data.extras, &data.notes, &data.overrides),
        group,
    );
    let host = public_authority(&st.cfg)
        .split('/')
        .next()
        .unwrap_or_default();
    let body = crate::ics_export::render_feed(&entries, &st.cfg.site_title, host, now, st.cfg.tz);
    (
        [(header::CONTENT_TYPE, "text/calendar; charset=utf-8")],
        body,
    )
        .into_response()
}

async fn healthz(State(st): State<AppState>) -> Response {
    let res = lock(&st.db).ping();
    match res {
        Ok(()) => (StatusCode::OK, "ok").into_response(),
        Err(e) => {
            tracing::error!(error = %e, "healthz: database ping failed");
            (StatusCode::SERVICE_UNAVAILABLE, "database unavailable").into_response()
        }
    }
}

async fn metrics(State(st): State<AppState>) -> Response {
    let read = {
        let db = lock(&st.db);
        (|| -> crate::store::Result<(SyncState, usize, usize)> {
            Ok((
                db.sync_state()?,
                db.google_events()?.len(),
                db.extra_events()?.len(),
            ))
        })()
    };
    let (sync, google, extra) = match read {
        Ok(v) => v,
        Err(e) => {
            tracing::error!(error = %e, "metrics: database read failed");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };
    let last = sync.last_success_at.map_or(0, |t| t.timestamp());
    let errors = st.metrics.sync_errors_total.load(Ordering::Relaxed);
    let mut out = String::new();
    let _ = write!(
        out,
        "# HELP terminy_sync_last_success_timestamp Unix time of the last successful sync (0 = never).\n\
         # TYPE terminy_sync_last_success_timestamp gauge\n\
         terminy_sync_last_success_timestamp {last}\n\
         # HELP terminy_sync_errors_total Failed sync attempts since start.\n\
         # TYPE terminy_sync_errors_total counter\n\
         terminy_sync_errors_total {errors}\n\
         # HELP terminy_events Stored events by source.\n\
         # TYPE terminy_events gauge\n\
         terminy_events{{source=\"google\"}} {google}\n\
         terminy_events{{source=\"extra\"}} {extra}\n\
         # HELP terminy_build_info Build information.\n\
         # TYPE terminy_build_info gauge\n\
         terminy_build_info{{version=\"{}\"}} 1\n",
        env!("CARGO_PKG_VERSION")
    );
    (
        [(
            header::CONTENT_TYPE,
            "text/plain; version=0.0.4; charset=utf-8",
        )],
        out,
    )
        .into_response()
}

async fn static_file(Path(file): Path<String>) -> Response {
    if file != *CSS_FILE {
        return not_found().await;
    }
    (
        [
            (header::CONTENT_TYPE, "text/css; charset=utf-8"),
            (header::CACHE_CONTROL, "public, max-age=31536000, immutable"),
        ],
        CSS,
    )
        .into_response()
}

async fn not_found() -> Response {
    (
        StatusCode::NOT_FOUND,
        [(
            HeaderName::from_static("content-type"),
            "text/plain; charset=utf-8",
        )],
        "Nie znaleziono",
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_month_is_strict() {
        assert_eq!(parse_month("2027-01"), Some((2027, 1)));
        assert_eq!(parse_month("2027-12"), Some((2027, 12)));
        for bad in [
            "2027-13", "2027-00", "2027-1", "27-01", "2027_01", "+027-01", "abcd-ef", "",
        ] {
            assert_eq!(parse_month(bad), None, "{bad}");
        }
    }

    #[test]
    fn terms_uses_polish_plural() {
        for (n, want) in [
            (1, "1 termin"),
            (2, "2 terminy"),
            (4, "4 terminy"),
            (5, "5 terminów"),
            (12, "12 terminów"),
            (14, "14 terminów"),
            (22, "22 terminy"),
            (25, "25 terminów"),
        ] {
            assert_eq!(terms(n), want);
        }
    }

    #[test]
    fn css_file_name_has_8_hex_hash() {
        let name = CSS_FILE.as_str();
        let hash = name
            .strip_prefix("style.")
            .and_then(|s| s.strip_suffix(".css"))
            .unwrap();
        assert_eq!(hash.len(), 8);
        assert!(hash.bytes().all(|b| b.is_ascii_hexdigit()));
    }

    #[test]
    fn unsafe_link_schemes_are_rejected() {
        assert!(is_safe_url("https://agh.edu.pl"));
        assert!(is_safe_url("mailto:a@b.pl"));
        assert!(!is_safe_url("javascript:alert(1)"));
        assert!(!is_safe_url(" JavaScript:alert(1)"));
    }
}
