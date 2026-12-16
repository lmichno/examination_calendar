use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use chrono::{DateTime, TimeZone, Utc};
use terminy::ics_import::parse_feed;
use terminy::store::{Db, SharedDb};
use terminy::sync::{Metrics, SyncOutcome, Syncer};
use wiremock::matchers::{header, method};
use wiremock::{Mock, MockServer, ResponseTemplate};

const FEED: &str = include_str!("fixtures/google.ics");

fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2027, 1, 10, 12, 0, 0).unwrap()
}

fn setup(server: &MockServer) -> (Syncer, SharedDb, Arc<Metrics>) {
    let db: SharedDb = Arc::new(Mutex::new(Db::open_in_memory().unwrap()));
    let metrics = Arc::new(Metrics::default());
    let syncer = Syncer::new(
        server.uri(),
        db.clone(),
        metrics.clone(),
        chrono_tz::Europe::Warsaw,
    );
    (syncer, db, metrics)
}

fn feed_len() -> usize {
    parse_feed(FEED, now(), chrono_tz::Europe::Warsaw)
        .unwrap()
        .events
        .len()
}

#[tokio::test]
async fn first_sync_stores_events_and_etag() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("ETag", "\"v1\"")
                .set_body_string(FEED),
        )
        .mount(&server)
        .await;
    let (syncer, db, metrics) = setup(&server);

    let outcome = syncer.sync_once(now()).await.unwrap();

    let n = feed_len();
    assert!(n > 0);
    assert!(matches!(outcome, SyncOutcome::Updated { events, .. } if events == n));
    let db = db.lock().unwrap();
    assert_eq!(db.sync_state().unwrap().etag.as_deref(), Some("\"v1\""));
    assert_eq!(db.google_events().unwrap().len(), n);
    assert_eq!(metrics.sync_errors_total.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn sends_conditional_headers_and_handles_304() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(header("If-None-Match", "\"v1\""))
        .respond_with(ResponseTemplate::new(304))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("ETag", "\"v1\"")
                .set_body_string(FEED),
        )
        .mount(&server)
        .await;
    let (syncer, db, _) = setup(&server);

    syncer.sync_once(now()).await.unwrap();
    let first = db.lock().unwrap().sync_state().unwrap().last_success_at;
    let later = now() + chrono::Duration::minutes(5);
    let outcome = syncer.sync_once(later).await.unwrap();

    assert!(matches!(outcome, SyncOutcome::NotModified));
    let db = db.lock().unwrap();
    let st = db.sync_state().unwrap();
    assert_ne!(st.last_success_at, first);
    assert_eq!(st.last_success_at, Some(later));
    assert_eq!(db.google_events().unwrap().len(), feed_len());
}

async fn bad_second_response(resp: ResponseTemplate) {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(header("If-None-Match", "\"v1\""))
        .respond_with(resp)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("ETag", "\"v1\"")
                .set_body_string(FEED),
        )
        .mount(&server)
        .await;
    let (syncer, db, metrics) = setup(&server);
    syncer.sync_once(now()).await.unwrap();

    assert!(syncer.sync_once(now()).await.is_err());

    let db = db.lock().unwrap();
    assert_eq!(db.google_events().unwrap().len(), feed_len());
    let err = db.sync_state().unwrap().last_error;
    assert!(err.is_some());
    assert!(!err.unwrap().contains("<html>"));
    assert_eq!(metrics.sync_errors_total.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn html_response_keeps_old_events() {
    bad_second_response(ResponseTemplate::new(200).set_body_string("<html>login</html>")).await;
}

#[tokio::test]
async fn server_error_keeps_old_events() {
    bad_second_response(ResponseTemplate::new(500)).await;
}

const EMPTY: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nEND:VCALENDAR\r\n";
/// Parses to zero events: one cancelled and one malformed VEVENT.
const ONLY_JUNK: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\n\
    BEGIN:VEVENT\r\nUID:c@example.test\r\nDTSTART:20270113T090000Z\r\nSTATUS:CANCELLED\r\nEND:VEVENT\r\n\
    BEGIN:VEVENT\r\nUID:m@example.test\r\nDTSTART:2027011\r\nEND:VEVENT\r\n\
    BEGIN:VEVENT\r\nUID:n@example.test\r\nDTSTART:20270114T090000Z\r\nSTATUS:CANCELLED\r\nEND:VEVENT\r\n\
    END:VCALENDAR\r\n";

async fn second_body(
    body: &'static str,
    allow_empty: bool,
) -> (MockServer, Syncer, SharedDb, Arc<Metrics>) {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(header("If-None-Match", "\"v1\""))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("ETag", "\"v2\"")
                .set_body_string(body),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("ETag", "\"v1\"")
                .set_body_string(FEED),
        )
        .mount(&server)
        .await;
    let (syncer, db, metrics) = setup(&server);
    let syncer = syncer.allow_empty(allow_empty);
    syncer.sync_once(now()).await.unwrap();
    (server, syncer, db, metrics)
}

#[tokio::test]
async fn empty_feed_is_an_error_and_keeps_events() {
    for body in [EMPTY, ONLY_JUNK] {
        let (_server, syncer, db, metrics) = second_body(body, false).await;

        let err = syncer.sync_once(now()).await.unwrap_err();

        let want = format!("feed is empty, previously {} events", feed_len());
        assert!(format!("{err:#}").contains(&want), "{err:#}");
        let db = db.lock().unwrap();
        assert_eq!(db.google_events().unwrap().len(), feed_len());
        let st = db.sync_state().unwrap();
        assert!(st.last_error.unwrap().contains(&want));
        assert_eq!(st.etag.as_deref(), Some("\"v1\""));
        assert_eq!(st.last_success_at, Some(now()));
        assert_eq!(metrics.sync_errors_total.load(Ordering::Relaxed), 1);
    }
}

#[tokio::test]
async fn empty_feed_with_allow_empty_clears_events() {
    let (_server, syncer, db, metrics) = second_body(EMPTY, true).await;

    let outcome = syncer.sync_once(now()).await.unwrap();

    assert!(matches!(
        outcome,
        SyncOutcome::Updated {
            events: 0,
            skipped: 0
        }
    ));
    assert!(db.lock().unwrap().google_events().unwrap().is_empty());
    assert_eq!(metrics.sync_errors_total.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn empty_feed_on_empty_db_is_fine() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_string(EMPTY))
        .mount(&server)
        .await;
    let (syncer, db, metrics) = setup(&server);

    let outcome = syncer.sync_once(now()).await.unwrap();

    assert!(matches!(outcome, SyncOutcome::Updated { events: 0, .. }));
    assert!(
        db.lock()
            .unwrap()
            .sync_state()
            .unwrap()
            .last_success_at
            .is_some()
    );
    assert_eq!(metrics.sync_errors_total.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn updated_outcome_reports_skipped() {
    let server = MockServer::start().await;
    let body = format!(
        "{}BEGIN:VEVENT\r\nUID:m@example.test\r\nDTSTART:2027011\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
        FEED.replace("\r\n", "\n")
            .replace('\n', "\r\n")
            .trim_end()
            .strip_suffix("END:VCALENDAR")
            .unwrap()
    );
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_string(body))
        .mount(&server)
        .await;
    let (syncer, _, _) = setup(&server);

    let outcome = syncer.sync_once(now()).await.unwrap();

    assert!(
        matches!(outcome, SyncOutcome::Updated { skipped: 1, .. }),
        "{outcome:?}"
    );
}
