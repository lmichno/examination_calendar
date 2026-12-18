use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{Request, Response, StatusCode, header};
use chrono::{DateTime, Duration, TimeZone, Utc};
use http_body_util::BodyExt;
use tower::ServiceExt;

use terminy::config::Config;
use terminy::model::{GoogleEvent, Level, NewAnnouncement, NewExtraEvent};
use terminy::store::Db;
use terminy::sync::Metrics;
use terminy::web::{AppState, router};

const CSP: &str = "default-src 'self'; style-src 'self'; img-src 'self'; script-src 'none'; frame-ancestors 'none'";

fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2027, 1, 10, 12, 0, 0).unwrap()
}

fn gev(uid: &str, title: &str, start: DateTime<Utc>) -> GoogleEvent {
    GoogleEvent {
        uid: uid.to_string(),
        recurrence_id: None,
        title: title.to_string(),
        starts_at: start,
        ends_at: Some(start + Duration::hours(2)),
        all_day: false,
        location: Some("A-0 s. 1".to_string()),
        description: None,
    }
}

fn state_with(db: Db) -> AppState {
    let cfg = Config::from_map(&HashMap::new()).unwrap();
    AppState {
        db: Arc::new(Mutex::new(db)),
        cfg: Arc::new(cfg),
        metrics: Arc::new(Metrics::default()),
        clock: Arc::new(now),
    }
}

/// Database with one synced Google event (fresh sync) and one extra event.
fn seeded() -> Db {
    let mut db = Db::open_in_memory().unwrap();
    db.replace_google_events(
        &[gev(
            "g1@google.com",
            "Analiza matematyczna",
            now() + Duration::days(3),
        )],
        "BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n",
        None,
        None,
        now() - Duration::minutes(5),
    )
    .unwrap();
    db.add_extra_event(&NewExtraEvent {
        title: "Konsultacje".to_string(),
        starts_at: now() + Duration::days(1),
        ends_at: None,
        all_day: false,
        location: None,
        description: None,
    })
    .unwrap();
    db
}

async fn send(state: AppState, req: Request<Body>) -> Response<Body> {
    router(state).oneshot(req).await.unwrap()
}

async fn get(state: AppState, uri: &str) -> Response<Body> {
    send(state, Request::get(uri).body(Body::empty()).unwrap()).await
}

async fn body(resp: Response<Body>) -> String {
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    String::from_utf8(bytes.to_vec()).unwrap()
}

fn header_str(resp: &Response<Body>, name: header::HeaderName) -> &str {
    resp.headers()
        .get(&name)
        .unwrap_or_else(|| panic!("missing header {name}"))
        .to_str()
        .unwrap()
}

fn css_path(html: &str) -> String {
    let start = html.find("/static/style.").expect("css link in html");
    let end = start + html[start..].find('"').unwrap();
    html[start..end].to_string()
}

#[tokio::test]
async fn index_renders_both_views_without_cookie() {
    let resp = get(state_with(seeded()), "/").await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(header_str(&resp, header::CACHE_CONTROL), "max-age=60");
    assert_eq!(header_str(&resp, header::CONTENT_SECURITY_POLICY), CSP);
    assert_eq!(header_str(&resp, header::X_CONTENT_TYPE_OPTIONS), "nosniff");
    assert_eq!(header_str(&resp, header::REFERRER_POLICY), "no-referrer");
    let html = body(resp).await;
    assert!(html.contains(r#"class="view-list""#), "{html}");
    assert!(html.contains(r#"class="view-month""#), "{html}");
    assert!(html.contains("Analiza matematyczna"));
    assert!(html.contains("dodatkowe"));
    assert!(html.contains("<title>Terminy</title>"));
}

#[tokio::test]
async fn view_param_sets_cookie_and_redirects() {
    let resp = get(state_with(seeded()), "/?view=month").await;
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    assert_eq!(header_str(&resp, header::LOCATION), "/");
    let cookie = header_str(&resp, header::SET_COOKIE);
    assert!(cookie.contains("view=month"), "{cookie}");
    assert!(cookie.contains("Max-Age=31536000"), "{cookie}");
    assert!(cookie.contains("Path=/"), "{cookie}");
    assert!(cookie.contains("SameSite=Lax"), "{cookie}");
}

#[tokio::test]
async fn view_redirect_keeps_valid_month_only() {
    let resp = get(state_with(seeded()), "/?view=month&month=2027-03").await;
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    assert_eq!(header_str(&resp, header::LOCATION), "/?month=2027-03");
    assert!(header_str(&resp, header::SET_COOKIE).contains("view=month"));

    let resp = get(state_with(seeded()), "/?month=2027-03&view=list").await;
    assert_eq!(header_str(&resp, header::LOCATION), "/?month=2027-03");

    let resp = get(state_with(seeded()), "/?view=month&month=%0d%0aevil").await;
    assert_eq!(header_str(&resp, header::LOCATION), "/");
}

#[tokio::test]
async fn invalid_view_param_is_ignored() {
    let resp = get(state_with(seeded()), "/?view=evil").await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(resp.headers().get(header::SET_COOKIE).is_none());
}

#[tokio::test]
async fn cookie_selects_single_view() {
    let req = Request::get("/")
        .header(header::COOKIE, "view=list")
        .body(Body::empty())
        .unwrap();
    let html = body(send(state_with(seeded()), req).await).await;
    assert!(html.contains(r#"class="view-list""#));
    assert!(!html.contains(r#"class="view-month""#));

    let req = Request::get("/")
        .header(header::COOKIE, "other=1; view=month")
        .body(Body::empty())
        .unwrap();
    let html = body(send(state_with(seeded()), req).await).await;
    assert!(!html.contains(r#"class="view-list""#));
    assert!(html.contains(r#"class="view-month""#));
}

#[tokio::test]
async fn month_param_navigates_and_garbage_falls_back() {
    let html = body(get(state_with(seeded()), "/?month=2027-03").await).await;
    assert!(html.contains("Marzec 2027"), "{html}");
    for bad in [
        "/?month=2027-13",
        "/?month=abc",
        "/?month=27-3",
        "/?month=2027-3",
    ] {
        let resp = get(state_with(seeded()), bad).await;
        assert_eq!(resp.status(), StatusCode::OK, "{bad}");
        let html = body(resp).await;
        assert!(html.contains("Styczeń 2027"), "{bad}");
    }
}

#[tokio::test]
async fn escapes_html_in_titles_and_notes() {
    let mut db = Db::open_in_memory().unwrap();
    db.replace_google_events(
        &[gev(
            "x@google.com",
            "<script>alert(1)</script>",
            now() + Duration::days(2),
        )],
        "",
        None,
        None,
        now(),
    )
    .unwrap();
    db.add_note("x@google.com", "<img src=x onerror=alert(2)>")
        .unwrap();
    let html = body(get(state_with(db), "/").await).await;
    // askama 0.16 escapes `<` as `&#60;`; both entity forms are equally safe.
    let escaped = |raw: &str| {
        let named = raw.replace('<', "&lt;").replace('>', "&gt;");
        let numeric = raw.replace('<', "&#60;").replace('>', "&#62;");
        html.contains(&named) || html.contains(&numeric)
    };
    assert!(escaped("<script>alert(1)</script>"), "{html}");
    assert!(!html.contains("<script>alert"));
    assert!(!html.contains("<img src=x"));
    assert!(escaped("<img src=x onerror=alert(2)>"));
}

#[tokio::test]
async fn shows_announcement_and_links() {
    let db = seeded();
    db.add_announcement(&NewAnnouncement {
        text: "Zmiana sali na egzaminie".to_string(),
        level: Level::Warning,
        starts_at: None,
        ends_at: None,
    })
    .unwrap();
    db.add_link("Plan zajęć", "https://plan.agh.edu.pl/", 1)
        .unwrap();
    let html = body(get(state_with(db), "/").await).await;
    assert!(html.contains("Zmiana sali na egzaminie"));
    assert!(html.contains(r#"href="https://plan.agh.edu.pl/""#));
    assert!(html.contains("Plan zajęć"));
    assert!(html.contains("webcal://terminy.pamelo.pl/calendar.ics"));
    assert!(html.contains("https://terminy.pamelo.pl/calendar.ics"));
}

#[tokio::test]
async fn hides_orphan_notes() {
    let db = seeded();
    db.add_note("g1@google.com", "Przynieść indeks").unwrap();
    db.add_note("gone@google.com", "Sierota z usuniętego terminu")
        .unwrap();
    let html = body(get(state_with(db), "/").await).await;
    assert!(html.contains("Przynieść indeks"));
    assert!(!html.contains("Sierota z usuniętego terminu"));
}

#[tokio::test]
async fn stale_sync_shows_warning() {
    let mut db = Db::open_in_memory().unwrap();
    db.replace_google_events(&[], "", None, None, now() - Duration::hours(2))
        .unwrap();
    let html = body(get(state_with(db), "/").await).await;
    assert!(html.contains("Dane mogą być nieaktualne"));
    // 10.01.2027 10:00 UTC = 11:00 Warsaw
    assert!(
        html.contains("Ostatnia aktualizacja: 10.01.2027 11:00"),
        "{html}"
    );

    let html = body(get(state_with(seeded()), "/").await).await;
    assert!(!html.contains("Dane mogą być nieaktualne"));

    let html = body(get(state_with(Db::open_in_memory().unwrap()), "/").await).await;
    assert!(html.contains("Dane mogą być nieaktualne"));
}

#[tokio::test]
async fn post_is_rejected() {
    let req = Request::post("/").body(Body::empty()).unwrap();
    let resp = send(state_with(seeded()), req).await;
    assert_eq!(resp.status(), StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(header_str(&resp, header::CONTENT_SECURITY_POLICY), CSP);
}

#[tokio::test]
async fn head_works_and_404_has_headers() {
    let req = Request::head("/").body(Body::empty()).unwrap();
    let resp = send(state_with(seeded()), req).await;
    assert_eq!(resp.status(), StatusCode::OK);

    let resp = get(state_with(seeded()), "/nope").await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    assert_eq!(header_str(&resp, header::CONTENT_SECURITY_POLICY), CSP);
    assert_eq!(header_str(&resp, header::X_CONTENT_TYPE_OPTIONS), "nosniff");
}

#[tokio::test]
async fn calendar_ics_has_content_type() {
    let resp = get(state_with(seeded()), "/calendar.ics").await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        header_str(&resp, header::CONTENT_TYPE),
        "text/calendar; charset=utf-8"
    );
    let ics = body(resp).await;
    assert!(ics.starts_with("BEGIN:VCALENDAR"));
    assert!(ics.contains("SUMMARY:Analiza matematyczna"));
    assert!(ics.contains("SUMMARY:Konsultacje"));
}

#[tokio::test]
async fn healthz_ok_without_google() {
    let resp = get(state_with(Db::open_in_memory().unwrap()), "/healthz").await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(body(resp).await, "ok");
}

#[tokio::test]
async fn metrics_exposes_sync_gauges() {
    let state = state_with(seeded());
    state
        .metrics
        .sync_errors_total
        .store(3, std::sync::atomic::Ordering::Relaxed);
    let resp = get(state, "/metrics").await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(header_str(&resp, header::CONTENT_TYPE).starts_with("text/plain; version=0.0.4"));
    let text = body(resp).await;
    let last = (now() - Duration::minutes(5)).timestamp();
    assert!(
        text.contains(&format!("terminy_sync_last_success_timestamp {last}")),
        "{text}"
    );
    assert!(text.contains("terminy_sync_errors_total 3"), "{text}");
    assert!(
        text.contains(r#"terminy_events{source="google"} 1"#),
        "{text}"
    );
    assert!(
        text.contains(r#"terminy_events{source="extra"} 1"#),
        "{text}"
    );
    assert!(text.contains(&format!(
        r#"terminy_build_info{{version="{}"}} 1"#,
        env!("CARGO_PKG_VERSION")
    )));

    let text = body(get(state_with(Db::open_in_memory().unwrap()), "/metrics").await).await;
    assert!(
        text.contains("terminy_sync_last_success_timestamp 0"),
        "{text}"
    );
}

#[tokio::test]
async fn static_css_is_immutable() {
    let html = body(get(state_with(seeded()), "/").await).await;
    let path = css_path(&html);
    assert!(path.ends_with(".css"), "{path}");
    let resp = get(state_with(seeded()), &path).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(header_str(&resp, header::CONTENT_TYPE).starts_with("text/css"));
    assert_eq!(
        header_str(&resp, header::CACHE_CONTROL),
        "public, max-age=31536000, immutable"
    );
    assert_eq!(header_str(&resp, header::CONTENT_SECURITY_POLICY), CSP);
    assert!(!body(resp).await.is_empty());

    let resp = get(state_with(seeded()), "/static/style.deadbeef.css").await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn page_weight_under_50kb() {
    let mut db = Db::open_in_memory().unwrap();
    let events: Vec<GoogleEvent> = (0..100)
        .map(|i| {
            let mut e = gev(
                &format!("ev{i}@google.com"),
                &format!("Egzamin z przedmiotu numer {i} (termin zerowy)"),
                now() + Duration::hours(i * 13 - 400),
            );
            e.description = Some("Opis terminu z Google".to_string());
            e
        })
        .collect();
    db.replace_google_events(&events, "", None, None, now())
        .unwrap();
    for i in (0..100).step_by(3) {
        db.add_note(&format!("ev{i}@google.com"), "Dopisek starosty do terminu")
            .unwrap();
    }
    let state = state_with(db);
    let html = body(get(state.clone(), "/").await).await;
    let css = body(get(state, &css_path(&html)).await).await;
    let total = html.len() + css.len();
    println!(
        "page weight: html={} css={} total={total}",
        html.len(),
        css.len()
    );
    assert!(total < 50_000, "html={} css={}", html.len(), css.len());
}

// --- groups ---

/// Two events split by group plus one for everyone, all upcoming.
fn grouped() -> Db {
    let mut db = Db::open_in_memory().unwrap();
    db.replace_google_events(
        &[
            gev("a", "SO 1 (GRUPY 1-4)", now() + Duration::days(3)),
            gev("b", "SO 1 (GRUPY 5-8)", now() + Duration::days(4)),
            gev("c", "Analiza wspólna", now() + Duration::days(5)),
        ],
        "BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n",
        None,
        None,
        now() - Duration::minutes(5),
    )
    .unwrap();
    db
}

async fn get_with_cookie(db: Db, uri: &str, cookie: &str) -> String {
    let req = Request::get(uri)
        .header(header::COOKIE, cookie)
        .body(Body::empty())
        .unwrap();
    body(send(state_with(db), req).await).await
}

#[tokio::test]
async fn group_param_sets_cookie_and_redirects() {
    let resp = get(state_with(grouped()), "/?group=5").await;
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    assert_eq!(header_str(&resp, header::LOCATION), "/");
    let cookie = header_str(&resp, header::SET_COOKIE);
    assert!(cookie.starts_with("group=5;"), "{cookie}");
    assert!(cookie.contains("SameSite=Lax"), "{cookie}");

    let resp = get(state_with(grouped()), "/?group=all&month=2027-02").await;
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    assert_eq!(header_str(&resp, header::LOCATION), "/?month=2027-02");
    assert!(header_str(&resp, header::SET_COOKIE).contains("Max-Age=0"));
}

#[tokio::test]
async fn invalid_group_param_is_ignored() {
    for bad in [
        "/?group=abc",
        "/?group=0",
        "/?group=-1",
        "/?group=256",
        "/?group=31",
    ] {
        let resp = get(state_with(grouped()), bad).await;
        assert_eq!(resp.status(), StatusCode::OK, "{bad}");
        assert!(resp.headers().get(header::SET_COOKIE).is_none(), "{bad}");
    }
}

#[tokio::test]
async fn group_cookie_filters_list() {
    let html = get_with_cookie(grouped(), "/", "view=list; group=6").await;
    assert!(html.contains("SO 1 (GRUPY 5-8)"), "{html}");
    assert!(html.contains("Analiza wspólna"));
    assert!(!html.contains("SO 1 (GRUPY 1-4)"));
    assert!(html.contains("Grupa 6"));
    assert!(html.contains("/calendar.ics?group=6"));
}

#[tokio::test]
async fn group_selector_lists_groups_up_to_max() {
    let html = body(get(state_with(grouped()), "/").await).await;
    assert!(html.contains(r#"class="groups""#), "{html}");
    assert!(html.contains(r#"href="/?group=8""#));
    assert!(!html.contains(r#"href="/?group=9""#));
    assert!(html.contains(r#"href="/?group=all" aria-current="true""#));
    assert!(!html.contains("Grupa "));
}

#[tokio::test]
async fn stale_group_cookie_still_offers_reset() {
    let html = get_with_cookie(grouped(), "/", "group=12").await;
    assert!(
        html.contains(r#"href="/?group=12" aria-current="true""#),
        "{html}"
    );
    assert!(html.contains(r#"href="/?group=all""#));
    assert!(html.contains("Analiza wspólna"));
}

#[tokio::test]
async fn group_selector_hidden_without_grouped_events() {
    let html = body(get(state_with(seeded()), "/").await).await;
    assert!(!html.contains(r#"class="groups""#));
}

#[tokio::test]
async fn feed_filters_by_group() {
    let all = body(get(state_with(grouped()), "/calendar.ics").await).await;
    assert!(all.contains("GRUPY 1-4") && all.contains("GRUPY 5-8"));
    let g2 = body(get(state_with(grouped()), "/calendar.ics?group=2").await).await;
    assert!(g2.contains("GRUPY 1-4"));
    assert!(!g2.contains("GRUPY 5-8"));
    assert!(g2.contains("Analiza wsp"));
}

// --- month navigation ---

fn db_with(events: &[GoogleEvent]) -> Db {
    let mut db = Db::open_in_memory().unwrap();
    db.replace_google_events(
        events,
        "BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n",
        None,
        None,
        now() - Duration::minutes(5),
    )
    .unwrap();
    db
}

fn feb(day: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2027, 2, day, 8, 0, 0).unwrap()
}

#[tokio::test]
async fn next_month_badge_counts_filtered_entries() {
    let events = [
        gev("a", "Luty A", feb(3)),
        gev("b", "Luty B (GRUPY 5-8)", feb(5)),
    ];
    let html = body(get(state_with(db_with(&events)), "/").await).await;
    assert!(html.contains(r#"<span class="badge">2</span>"#), "{html}");
    assert!(html.contains("Następny miesiąc, 2 terminy"));

    let html = get_with_cookie(db_with(&events), "/", "group=1").await;
    assert!(html.contains(r#"<span class="badge">1</span>"#), "{html}");
    assert!(html.contains("Następny miesiąc, 1 termin\""));

    let html = body(get(state_with(seeded()), "/").await).await;
    assert!(!html.contains(r#"class="badge""#));
}

#[tokio::test]
async fn badge_label_uses_polish_plural() {
    let events: Vec<GoogleEvent> = (1..=12)
        .map(|d| gev(&format!("e{d}"), &format!("E{d}"), feb(d)))
        .collect();
    let html = body(get(state_with(db_with(&events)), "/").await).await;
    assert!(html.contains("Następny miesiąc, 12 terminów"), "{html}");
}

#[tokio::test]
async fn empty_month_hint() {
    let events = [gev(
        "a",
        "Jedyny",
        Utc.with_ymd_and_hms(2027, 2, 20, 8, 0, 0).unwrap(),
    )];
    let html = body(get(state_with(db_with(&events)), "/").await).await;
    assert!(
        html.contains("Brak kolejnych egzaminów w tym miesiącu"),
        "{html}"
    );
    assert!(html.contains(r#"<a href="/?month=2027-02">20 lutego</a>"#));

    let html = body(get(state_with(db_with(&events)), "/?month=2027-03").await).await;
    assert!(!html.contains("Brak kolejnych egzaminów w tym miesiącu"));

    let html = body(get(state_with(seeded()), "/").await).await;
    assert!(!html.contains("Brak kolejnych egzaminów w tym miesiącu"));
}

#[tokio::test]
async fn view_switch_keeps_month() {
    let html = body(get(state_with(seeded()), "/?month=2027-03").await).await;
    assert!(
        html.contains(r#"href="/?view=list&#38;month=2027-03""#),
        "{html}"
    );
    assert!(html.contains(r#"href="/?view=month&#38;month=2027-03""#));
    let html = body(get(state_with(seeded()), "/").await).await;
    assert!(html.contains(r#"href="/?view=list""#));
}

#[tokio::test]
async fn month_section_has_mobile_list() {
    let events = [gev("a", "Lutowy egzamin", feb(3))];
    let html = get_with_cookie(db_with(&events), "/?month=2027-02", "view=month").await;
    let mlist = &html[html.find(r#"class="mlist""#).expect("mlist")..];
    assert!(mlist.contains("Lutowy egzamin"));
    let html = get_with_cookie(db_with(&events), "/?month=2027-03", "view=month").await;
    assert!(html.contains("Brak terminów w tym miesiącu"));
    // Without a cookie phones get the list view, so the month list is not sent.
    let html = body(get(state_with(db_with(&events)), "/?month=2027-02").await).await;
    assert!(!html.contains(r#"class="mlist""#));
}

#[tokio::test]
async fn empty_month_hint_replaces_empty_month_list_text() {
    let events = [gev("a", "Jedyny", feb(20))];
    let html = get_with_cookie(db_with(&events), "/", "view=month").await;
    assert!(
        html.contains("Brak kolejnych egzaminów w tym miesiącu"),
        "{html}"
    );
    assert!(!html.contains("Brak terminów w tym miesiącu"), "{html}");
}
