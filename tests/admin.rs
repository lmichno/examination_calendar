use assert_cmd::Command;
use chrono::{TimeZone, Utc};
use predicates::prelude::*;
use serde_json::Value;
use tempfile::TempDir;
use terminy::model::GoogleEvent;
use terminy::store::Db;

struct Env {
    dir: TempDir,
}

impl Env {
    fn new() -> Env {
        Env {
            dir: TempDir::new().unwrap(),
        }
    }

    fn db_path(&self) -> std::path::PathBuf {
        self.dir.path().join("t.db")
    }

    fn cmd(&self) -> Command {
        let mut c = Command::cargo_bin("terminy").unwrap();
        c.env("DATABASE_PATH", self.db_path())
            .env_remove("ICS_URL")
            .env_remove("PORT")
            .env_remove("TZ_NAME")
            .env_remove("SYNC_INTERVAL")
            .env_remove("PUBLIC_URL")
            .env_remove("SITE_TITLE");
        c
    }

    fn admin(&self, args: &[&str]) -> assert_cmd::assert::Assert {
        self.cmd().arg("admin").args(args).assert()
    }

    fn json(&self, args: &[&str]) -> Value {
        let out = self.cmd().arg("admin").args(args).output().unwrap();
        assert!(out.status.success(), "{out:?}");
        serde_json::from_slice(&out.stdout).expect("stdout must be pure JSON")
    }

    fn seed_google(&self, uids: &[&str]) {
        let titled: Vec<(&str, String)> =
            uids.iter().map(|u| (*u, format!("Google {u}"))).collect();
        self.seed_google_titled(&titled);
    }

    fn seed_google_titled(&self, events: &[(&str, String)]) {
        let mut db = Db::open(&self.db_path()).unwrap();
        let events: Vec<GoogleEvent> = events
            .iter()
            .map(|(u, title)| GoogleEvent {
                uid: u.to_string(),
                recurrence_id: None,
                title: title.clone(),
                starts_at: Utc.with_ymd_and_hms(2030, 1, 15, 9, 0, 0).unwrap(),
                ends_at: None,
                all_day: false,
                location: None,
                description: None,
            })
            .collect();
        db.replace_google_events(&events, "", None, None, Utc::now())
            .unwrap();
    }
}

#[test]
fn event_add_then_list_json() {
    let e = Env::new();
    e.admin(&[
        "event",
        "add",
        "--title",
        "Kolokwium",
        "--date",
        "2027-01-14",
        "--time",
        "10:00",
    ])
    .success();
    let v = e.json(&["list", "--all", "--json"]);
    let ev = &v["entries"][0];
    assert_eq!(ev["title"], "Kolokwium");
    assert_eq!(ev["starts_at"], "2027-01-14T09:00:00Z");
    assert_eq!(ev["all_day"], false);
    for k in ["entries", "notes", "orphans", "announcements", "links"] {
        assert!(v[k].is_array(), "missing {k}");
    }
}

#[test]
fn event_add_without_time_is_all_day() {
    let e = Env::new();
    e.admin(&["event", "add", "--title", "Dzień", "--date", "2027-01-14"])
        .success();
    let v = e.json(&["list", "--all", "--json"]);
    assert_eq!(v["entries"][0]["all_day"], true);
    assert_eq!(v["entries"][0]["starts_at"], "2027-01-13T23:00:00Z");
}

#[test]
fn event_edit_changes_only_given_flags() {
    let e = Env::new();
    e.admin(&[
        "event",
        "add",
        "--title",
        "A",
        "--date",
        "2027-01-14",
        "--time",
        "10:00",
        "--place",
        "s.1",
    ])
    .success();
    e.admin(&["event", "edit", "1", "--time", "12:30"])
        .success();
    let v = e.json(&["list", "--all", "--json"]);
    assert_eq!(v["entries"][0]["title"], "A");
    assert_eq!(v["entries"][0]["location"], "s.1");
    assert_eq!(v["entries"][0]["starts_at"], "2027-01-14T11:30:00Z");
}

#[test]
fn event_end_before_start_is_rejected() {
    let e = Env::new();
    e.admin(&[
        "event",
        "add",
        "--title",
        "A",
        "--date",
        "2027-01-14",
        "--time",
        "10:00",
        "--end-time",
        "09:00",
    ])
    .code(2);
}

#[test]
fn bad_date_is_rejected_with_code_2() {
    let e = Env::new();
    e.admin(&["event", "add", "--title", "A", "--date", "14.01.2027"])
        .code(2)
        .stderr(predicate::str::contains("YYYY-MM-DD"));
}

#[test]
fn note_add_rejects_unknown_uid() {
    let e = Env::new();
    e.admin(&["note", "add", "nope", "x"])
        .code(2)
        .stderr(predicate::str::contains("terminy admin google"));
}

#[test]
fn note_add_for_known_uid_works() {
    let e = Env::new();
    e.seed_google(&["u1"]);
    e.admin(&["note", "add", "u1", "Zakres: test"]).success();
    let v = e.json(&["list", "--all", "--json"]);
    assert_eq!(v["notes"][0]["text"], "Zakres: test");
    assert_eq!(v["entries"][0]["notes"][0], "Zakres: test");
}

#[test]
fn rm_missing_returns_code_3() {
    let e = Env::new();
    e.admin(&["event", "rm", "99"]).code(3);
    e.admin(&["note", "rm", "99"]).code(3);
    e.admin(&["announce", "rm", "99"]).code(3);
    e.admin(&["link", "rm", "99"]).code(3);
    e.admin(&["event", "edit", "99", "--title", "x"]).code(3);
}

#[test]
fn announce_until_is_end_of_day() {
    let e = Env::new();
    e.admin(&[
        "announce",
        "add",
        "Zmiana",
        "--level",
        "warning",
        "--from",
        "2027-01-10",
        "--until",
        "2027-01-14",
    ])
    .success();
    let v = e.json(&["list", "--json"]);
    let a = &v["announcements"][0];
    assert_eq!(a["level"], "warning");
    assert_eq!(a["starts_at"], "2027-01-09T23:00:00Z");
    assert_eq!(a["ends_at"], "2027-01-14T23:00:00Z");
}

#[test]
fn link_add_rejects_non_http_url() {
    let e = Env::new();
    e.admin(&["link", "add", "x", "javascript:alert(1)"])
        .code(2);
    e.admin(&["link", "add", "Plan", "https://example.com/plan"])
        .success();
    let v = e.json(&["list", "--json"]);
    assert_eq!(v["links"][0]["url"], "https://example.com/plan");
}

#[test]
fn backup_writes_copy() {
    let e = Env::new();
    e.admin(&["event", "add", "--title", "A", "--date", "2027-01-14"])
        .success();
    let dest = e.dir.path().join("copy.db");
    e.admin(&["backup", dest.to_str().unwrap()]).success();
    assert!(dest.metadata().unwrap().len() > 0);
    let copy = Db::open(&dest).unwrap();
    assert_eq!(copy.extra_events().unwrap().len(), 1);
}

#[test]
fn orphan_note_is_listed() {
    let e = Env::new();
    e.seed_google(&["u1"]);
    e.admin(&["note", "add", "u1", "dopisek"]).success();
    e.seed_google(&["other"]);
    e.admin(&["list"])
        .success()
        .stdout(predicate::str::contains("[osierocony]"));
    let v = e.json(&["list", "--json"]);
    assert_eq!(v["orphans"][0]["google_uid"], "u1");
}

#[test]
fn google_lists_events_as_json() {
    let e = Env::new();
    e.seed_google(&["u1"]);
    let v = e.json(&["google", "--from", "2029-01-01", "--json"]);
    assert_eq!(v[0]["uid"], "u1");
}

#[test]
fn serve_without_ics_url_fails() {
    let e = Env::new();
    e.cmd()
        .arg("serve")
        .assert()
        .code(2)
        .stderr(predicate::str::contains("ICS_URL"));
}

#[test]
fn healthcheck_fails_when_nothing_listens() {
    let e = Env::new();
    e.cmd().env("PORT", "1").arg("healthcheck").assert().code(1);
}

#[test]
fn healthcheck_bad_config_exits_1() {
    let e = Env::new();
    e.cmd()
        .env("PORT", "abc")
        .arg("healthcheck")
        .assert()
        .code(1);
}

#[test]
fn event_edit_date_with_end_time_uses_new_date() {
    let e = Env::new();
    e.admin(&[
        "event",
        "add",
        "--title",
        "A",
        "--date",
        "2027-01-14",
        "--time",
        "10:00",
        "--end-time",
        "12:00",
    ])
    .success();
    e.admin(&[
        "event",
        "edit",
        "1",
        "--date",
        "2027-01-20",
        "--end-time",
        "13:00",
    ])
    .success();
    let v = e.json(&["list", "--all", "--json"]);
    assert_eq!(v["entries"][0]["starts_at"], "2027-01-20T09:00:00Z");
    assert_eq!(v["entries"][0]["ends_at"], "2027-01-20T12:00:00Z");
}

#[test]
fn event_edit_date_keeps_duration() {
    let e = Env::new();
    e.admin(&[
        "event",
        "add",
        "--title",
        "A",
        "--date",
        "2027-01-14",
        "--time",
        "10:00",
        "--end-date",
        "2027-01-15",
        "--end-time",
        "12:00",
    ])
    .success();
    e.admin(&["event", "edit", "1", "--date", "2027-01-20"])
        .success();
    let v = e.json(&["list", "--all", "--json"]);
    assert_eq!(v["entries"][0]["starts_at"], "2027-01-20T09:00:00Z");
    assert_eq!(v["entries"][0]["ends_at"], "2027-01-21T11:00:00Z");

    // Same-day timed and all-day events also keep their span.
    e.admin(&[
        "event",
        "add",
        "--title",
        "B",
        "--date",
        "2027-02-01",
        "--end-date",
        "2027-02-03",
    ])
    .success();
    e.admin(&["event", "edit", "2", "--date", "2027-02-10"])
        .success();
    let v = e.json(&["list", "--all", "--json"]);
    let b = v["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["title"] == "B")
        .unwrap();
    assert_eq!(b["starts_at"], "2027-02-09T23:00:00Z");
    assert_eq!(b["ends_at"], "2027-02-12T23:00:00Z");
}

fn warsaw_day(offset_days: i64) -> String {
    let today = Utc::now()
        .with_timezone(&chrono_tz::Europe::Warsaw)
        .date_naive();
    (today + chrono::Duration::days(offset_days))
        .format("%Y-%m-%d")
        .to_string()
}

fn entry_titles(v: &Value) -> Vec<String> {
    v["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["title"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn list_hides_yesterdays_all_day_event() {
    let e = Env::new();
    let (before, yesterday, today) = (warsaw_day(-2), warsaw_day(-1), warsaw_day(0));
    // Exclusive ends_at == today 00:00 Warsaw: already over, must be hidden.
    e.admin(&[
        "event",
        "add",
        "--title",
        "Wczoraj",
        "--date",
        &before,
        "--end-date",
        &yesterday,
    ])
    .success();
    e.admin(&["event", "add", "--title", "Dzis", "--date", &today])
        .success();
    let titles = entry_titles(&e.json(&["list", "--json"]));
    assert!(!titles.contains(&"Wczoraj".to_string()), "{titles:?}");
    assert!(titles.contains(&"Dzis".to_string()), "{titles:?}");
}

#[test]
fn google_filter_uses_exclusive_end() {
    let e = Env::new();
    let midnight = |d: &str| {
        let d = chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").unwrap();
        chrono::TimeZone::from_local_datetime(
            &chrono_tz::Europe::Warsaw,
            &d.and_hms_opt(0, 0, 0).unwrap(),
        )
        .unwrap()
        .to_utc()
    };
    let ev = |uid: &str, from: &str, to: &str| GoogleEvent {
        uid: uid.into(),
        recurrence_id: None,
        title: uid.into(),
        starts_at: midnight(from),
        ends_at: Some(midnight(to)),
        all_day: true,
        location: None,
        description: None,
    };
    let mut db = Db::open(&e.db_path()).unwrap();
    db.replace_google_events(
        &[
            ev("over", &warsaw_day(-2), &warsaw_day(0)),
            ev("running", &warsaw_day(-1), &warsaw_day(1)),
        ],
        "",
        None,
        None,
        Utc::now(),
    )
    .unwrap();
    drop(db);
    let v = e.json(&["google", "--json"]);
    let uids: Vec<_> = v
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["uid"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(uids, vec!["running".to_string()]);
}

#[test]
fn dst_gap_time_is_rejected() {
    let e = Env::new();
    e.admin(&[
        "event",
        "add",
        "--title",
        "A",
        "--date",
        "2027-03-28",
        "--time",
        "02:30",
    ])
    .code(2);
}

#[test]
fn announce_until_across_dst() {
    let e = Env::new();
    e.admin(&["announce", "add", "x", "--until", "2027-03-28"])
        .success();
    let v = e.json(&["list", "--json"]);
    assert_eq!(v["announcements"][0]["ends_at"], "2027-03-28T22:00:00Z");
}

#[test]
fn all_day_end_date_is_exclusive() {
    let e = Env::new();
    e.admin(&[
        "event",
        "add",
        "--title",
        "A",
        "--date",
        "2027-01-14",
        "--end-date",
        "2027-01-16",
    ])
    .success();
    let v = e.json(&["list", "--all", "--json"]);
    assert_eq!(v["entries"][0]["ends_at"], "2027-01-16T23:00:00Z");
}

const EMPTY_FEED: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nEND:VCALENDAR\r\n";

#[tokio::test(flavor = "multi_thread")]
async fn sync_refuses_empty_feed_unless_allowed() {
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_string(EMPTY_FEED))
        .mount(&server)
        .await;
    let url = server.uri();
    let e = Env::new();
    e.seed_google(&["u1", "u2"]);

    let run = |args: &[&str]| {
        e.cmd()
            .env("ICS_URL", &url)
            .arg("admin")
            .args(args)
            .assert()
    };
    run(&["sync"]).code(1).stderr(predicate::str::contains(
        "feed is empty, previously 2 events",
    ));
    let list = e.json(&["google", "--json", "--from", "2000-01-01"]);
    assert_eq!(list.as_array().unwrap().len(), 2);

    run(&["sync", "--allow-empty"])
        .success()
        .stdout(predicate::str::contains("Zsynchronizowano: 0 terminów"))
        .stdout(predicate::str::contains("pominięto: 0"));
    let list = e.json(&["google", "--json", "--from", "2000-01-01"]);
    assert!(list.as_array().unwrap().is_empty());
}

#[test]
fn group_set_and_rm_roundtrip() {
    let e = Env::new();
    e.seed_google_titled(&[("u1", "SO 1 (GRUPY 5-8)".to_string())]);
    let g = |e: &Env| e.json(&["google", "--from", "2030-01-01", "--json"])[0].clone();
    let v = g(&e);
    assert_eq!(v["groups"], "5-8");
    assert_eq!(v["groups_source"], "title");

    e.admin(&["group", "set", "u1", "all"]).success();
    let v = g(&e);
    assert_eq!(v["groups"], Value::Null);
    assert_eq!(v["groups_source"], "override");
    let l = e.json(&["list", "--all", "--json"]);
    assert_eq!(l["entries"][0]["groups"], Value::Null);
    assert_eq!(l["entries"][0]["groups_source"], "override");

    e.admin(&["group", "set", "u1", "2-3"]).success();
    assert_eq!(g(&e)["groups"], "2-3");
    e.admin(&["group", "rm", "u1"]).success();
    let v = g(&e);
    assert_eq!(v["groups"], "5-8");
    assert_eq!(v["groups_source"], "title");
    e.admin(&["list", "--all"])
        .success()
        .stdout(predicate::str::contains("gr. 5-8"));
}

#[test]
fn group_set_rejects_unknown_uid_and_bad_spec() {
    let e = Env::new();
    e.seed_google(&["u1"]);
    e.admin(&["group", "set", "nope", "3"])
        .failure()
        .stderr(predicate::str::contains("UID"));
    e.admin(&["group", "set", "u1", "8-5"])
        .failure()
        .stderr(predicate::str::contains("Grupy:"));
    e.admin(&["group", "rm", "u1"])
        .failure()
        .stderr(predicate::str::contains("Brak nadpisania grup"));
}

#[test]
fn orphan_group_override_is_listed() {
    let e = Env::new();
    e.seed_google(&["u1"]);
    e.admin(&["group", "set", "u1", "3"]).success();
    e.seed_google(&["other"]);
    let l = e.json(&["list", "--all", "--json"]);
    assert_eq!(l["orphan_overrides"][0]["google_uid"], "u1");
    e.admin(&["list"])
        .success()
        .stdout(predicate::str::contains("u1: 3 [osierocony]"));
}
