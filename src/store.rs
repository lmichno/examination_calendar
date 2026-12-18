//! SQLite store: connection, migrations and CRUD for all tables.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, SecondsFormat, Utc};
use rusqlite::{Connection, Row, params};

use crate::groups::GroupRange;
use crate::model::{
    Announcement, ExtraEvent, GoogleEvent, GroupOverride, Level, Link, NewAnnouncement,
    NewExtraEvent, Note, SyncState,
};

#[derive(thiserror::Error, Debug)]
pub enum StoreError {
    #[error("{0} {1} nie istnieje")]
    NotFound(&'static str, i64),
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
}

pub type Result<T> = std::result::Result<T, StoreError>;

pub type SharedDb = Arc<Mutex<Db>>;

/// Migrations indexed by `PRAGMA user_version`: entry `i` upgrades version `i` to `i + 1`.
/// Times are RFC3339 UTC TEXT (fixed format, so they sort lexicographically).
const MIGRATIONS: &[&str] = &[
    r#"
CREATE TABLE google_events (
    uid           TEXT NOT NULL,
    recurrence_id TEXT NOT NULL DEFAULT '',
    title         TEXT NOT NULL,
    starts_at     TEXT NOT NULL,
    ends_at       TEXT,
    all_day       INTEGER NOT NULL DEFAULT 0,
    location      TEXT,
    description   TEXT,
    PRIMARY KEY (uid, recurrence_id)
);
CREATE TABLE notes (
    id         INTEGER PRIMARY KEY,
    google_uid TEXT NOT NULL,
    text       TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
);
CREATE INDEX notes_google_uid ON notes (google_uid);
CREATE TABLE extra_events (
    id          INTEGER PRIMARY KEY,
    title       TEXT NOT NULL,
    starts_at   TEXT NOT NULL,
    ends_at     TEXT,
    all_day     INTEGER NOT NULL DEFAULT 0,
    location    TEXT,
    description TEXT,
    created_at  TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    updated_at  TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
);
CREATE TABLE announcements (
    id        INTEGER PRIMARY KEY,
    text      TEXT NOT NULL,
    level     TEXT NOT NULL CHECK (level IN ('info', 'warning')),
    starts_at TEXT,
    ends_at   TEXT
);
CREATE TABLE links (
    id       INTEGER PRIMARY KEY,
    label    TEXT NOT NULL,
    url      TEXT NOT NULL,
    position INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE sync_state (
    id              INTEGER PRIMARY KEY CHECK (id = 1),
    etag            TEXT,
    last_modified   TEXT,
    raw_ics         TEXT,
    last_success_at TEXT,
    last_error      TEXT,
    last_error_at   TEXT
);
INSERT INTO sync_state (id) VALUES (1);
"#,
    r#"
-- groups: 'all' (for everyone despite a title marker) or a GroupRange like '5-8' / '3'.
CREATE TABLE group_overrides (
    google_uid TEXT PRIMARY KEY,
    groups     TEXT NOT NULL
);
"#,
];

fn ts(dt: &DateTime<Utc>) -> String {
    dt.to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn ts_opt(dt: &Option<DateTime<Utc>>) -> Option<String> {
    dt.as_ref().map(ts)
}

fn conv_err(idx: usize, e: impl std::error::Error + Send + Sync + 'static) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(idx, rusqlite::types::Type::Text, Box::new(e))
}

fn get_dt(row: &Row, idx: usize) -> rusqlite::Result<DateTime<Utc>> {
    let s: String = row.get(idx)?;
    DateTime::parse_from_rfc3339(&s)
        .map(|d| d.with_timezone(&Utc))
        .map_err(|e| conv_err(idx, e))
}

fn get_dt_opt(row: &Row, idx: usize) -> rusqlite::Result<Option<DateTime<Utc>>> {
    let s: Option<String> = row.get(idx)?;
    s.map(|s| {
        DateTime::parse_from_rfc3339(&s)
            .map(|d| d.with_timezone(&Utc))
            .map_err(|e| conv_err(idx, e))
    })
    .transpose()
}

fn get_level(row: &Row, idx: usize) -> rusqlite::Result<Level> {
    let s: String = row.get(idx)?;
    Level::parse(&s).ok_or_else(|| {
        conv_err(
            idx,
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("unknown level {s:?}"),
            ),
        )
    })
}

fn check_found(changed: usize, what: &'static str, id: i64) -> Result<()> {
    if changed == 0 {
        Err(StoreError::NotFound(what, id))
    } else {
        Ok(())
    }
}

pub struct Db {
    conn: Connection,
}

impl Db {
    /// Opens (creating if needed) the database file in WAL mode and runs migrations.
    pub fn open(path: &Path) -> Result<Db> {
        let conn = Connection::open(path)?;
        conn.busy_timeout(Duration::from_millis(5000))?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.pragma_update_and_check(None, "journal_mode", "WAL", |_| Ok(()))?;
        let mut db = Db { conn };
        db.migrate()?;
        Ok(db)
    }

    pub fn open_in_memory() -> Result<Db> {
        let conn = Connection::open_in_memory()?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        let mut db = Db { conn };
        db.migrate()?;
        Ok(db)
    }

    fn migrate(&mut self) -> Result<()> {
        // IMMEDIATE so two processes starting together serialize on the version check.
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let current: i64 = tx.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        for (i, sql) in MIGRATIONS.iter().enumerate().skip(current as usize) {
            tx.execute_batch(sql)?;
            tx.pragma_update(None, "user_version", i as i64 + 1)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Cheap liveness check for `/healthz`.
    pub fn ping(&self) -> Result<()> {
        self.conn
            .query_row("SELECT 1", [], |r| r.get::<_, i64>(0))?;
        Ok(())
    }

    // --- sync ---

    /// Replaces the whole `google_events` set and stores the raw feed and validators in one
    /// transaction. Clears the last error (this is a successful sync).
    pub fn replace_google_events(
        &mut self,
        events: &[GoogleEvent],
        raw_ics: &str,
        etag: Option<&str>,
        last_modified: Option<&str>,
        at: DateTime<Utc>,
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM google_events", [])?;
        {
            let mut stmt = tx.prepare(
                "INSERT OR REPLACE INTO google_events
                 (uid, recurrence_id, title, starts_at, ends_at, all_day, location, description)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            )?;
            for e in events {
                stmt.execute(params![
                    e.uid,
                    e.recurrence_id.as_deref().unwrap_or(""),
                    e.title,
                    ts(&e.starts_at),
                    ts_opt(&e.ends_at),
                    e.all_day,
                    e.location,
                    e.description,
                ])?;
            }
        }
        tx.execute(
            "UPDATE sync_state SET etag = ?1, last_modified = ?2, raw_ics = ?3,
             last_success_at = ?4, last_error = NULL, last_error_at = NULL WHERE id = 1",
            params![etag, last_modified, raw_ics, ts(&at)],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// 304 from Google: data is current, so this counts as a success.
    pub fn record_sync_not_modified(&self, at: DateTime<Utc>) -> Result<()> {
        self.conn.execute(
            "UPDATE sync_state SET last_success_at = ?1, last_error = NULL, last_error_at = NULL
             WHERE id = 1",
            params![ts(&at)],
        )?;
        Ok(())
    }

    pub fn record_sync_error(&self, err: &str, at: DateTime<Utc>) -> Result<()> {
        self.conn.execute(
            "UPDATE sync_state SET last_error = ?1, last_error_at = ?2 WHERE id = 1",
            params![err, ts(&at)],
        )?;
        Ok(())
    }

    pub fn sync_state(&self) -> Result<SyncState> {
        Ok(self.conn.query_row(
            "SELECT etag, last_modified, last_success_at, last_error, last_error_at
             FROM sync_state WHERE id = 1",
            [],
            |r| {
                Ok(SyncState {
                    etag: r.get(0)?,
                    last_modified: r.get(1)?,
                    last_success_at: get_dt_opt(r, 2)?,
                    last_error: r.get(3)?,
                    last_error_at: get_dt_opt(r, 4)?,
                })
            },
        )?)
    }

    pub fn google_events(&self) -> Result<Vec<GoogleEvent>> {
        let mut stmt = self.conn.prepare(
            "SELECT uid, recurrence_id, title, starts_at, ends_at, all_day, location, description
             FROM google_events ORDER BY starts_at, uid, recurrence_id",
        )?;
        let rows = stmt.query_map([], |r| {
            let rec: String = r.get(1)?;
            Ok(GoogleEvent {
                uid: r.get(0)?,
                recurrence_id: (!rec.is_empty()).then_some(rec),
                title: r.get(2)?,
                starts_at: get_dt(r, 3)?,
                ends_at: get_dt_opt(r, 4)?,
                all_day: r.get(5)?,
                location: r.get(6)?,
                description: r.get(7)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    // --- extra events ---

    pub fn add_extra_event(&self, e: &NewExtraEvent) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO extra_events (title, starts_at, ends_at, all_day, location, description)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                e.title,
                ts(&e.starts_at),
                ts_opt(&e.ends_at),
                e.all_day,
                e.location,
                e.description
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn update_extra_event(&self, id: i64, e: &NewExtraEvent) -> Result<()> {
        let n = self.conn.execute(
            "UPDATE extra_events SET title = ?1, starts_at = ?2, ends_at = ?3, all_day = ?4,
             location = ?5, description = ?6,
             updated_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now') WHERE id = ?7",
            params![
                e.title,
                ts(&e.starts_at),
                ts_opt(&e.ends_at),
                e.all_day,
                e.location,
                e.description,
                id
            ],
        )?;
        check_found(n, "termin", id)
    }

    pub fn delete_extra_event(&self, id: i64) -> Result<()> {
        let n = self
            .conn
            .execute("DELETE FROM extra_events WHERE id = ?1", params![id])?;
        check_found(n, "termin", id)
    }

    pub fn extra_events(&self) -> Result<Vec<ExtraEvent>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, title, starts_at, ends_at, all_day, location, description
             FROM extra_events ORDER BY starts_at, id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(ExtraEvent {
                id: r.get(0)?,
                data: NewExtraEvent {
                    title: r.get(1)?,
                    starts_at: get_dt(r, 2)?,
                    ends_at: get_dt_opt(r, 3)?,
                    all_day: r.get(4)?,
                    location: r.get(5)?,
                    description: r.get(6)?,
                },
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    // --- notes ---

    pub fn add_note(&self, google_uid: &str, text: &str) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO notes (google_uid, text) VALUES (?1, ?2)",
            params![google_uid, text],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn update_note(&self, id: i64, text: &str) -> Result<()> {
        let n = self.conn.execute(
            "UPDATE notes SET text = ?1, updated_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
             WHERE id = ?2",
            params![text, id],
        )?;
        check_found(n, "dopisek", id)
    }

    pub fn delete_note(&self, id: i64) -> Result<()> {
        let n = self
            .conn
            .execute("DELETE FROM notes WHERE id = ?1", params![id])?;
        check_found(n, "dopisek", id)
    }

    pub fn notes(&self) -> Result<Vec<Note>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, google_uid, text FROM notes ORDER BY id")?;
        let rows = stmt.query_map([], |r| {
            Ok(Note {
                id: r.get(0)?,
                google_uid: r.get(1)?,
                text: r.get(2)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    // --- group overrides ---

    /// `None` = the event is for everyone, whatever its title says.
    pub fn set_group_override(&self, google_uid: &str, groups: Option<GroupRange>) -> Result<()> {
        let value = groups.map_or_else(|| "all".to_string(), |g| g.to_string());
        self.conn.execute(
            "INSERT INTO group_overrides (google_uid, groups) VALUES (?1, ?2)
             ON CONFLICT (google_uid) DO UPDATE SET groups = excluded.groups",
            params![google_uid, value],
        )?;
        Ok(())
    }

    /// Whether an override existed.
    pub fn delete_group_override(&self, google_uid: &str) -> Result<bool> {
        let n = self.conn.execute(
            "DELETE FROM group_overrides WHERE google_uid = ?1",
            params![google_uid],
        )?;
        Ok(n > 0)
    }

    pub fn group_overrides(&self) -> Result<Vec<GroupOverride>> {
        let mut stmt = self
            .conn
            .prepare("SELECT google_uid, groups FROM group_overrides ORDER BY rowid")?;
        let rows = stmt.query_map([], |r| {
            let raw: String = r.get(1)?;
            let groups = if raw == "all" {
                None
            } else {
                Some(GroupRange::parse_spec(&raw).ok_or_else(|| {
                    conv_err(
                        1,
                        std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            format!("bad groups {raw:?}"),
                        ),
                    )
                })?)
            };
            Ok(GroupOverride {
                google_uid: r.get(0)?,
                groups,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    // --- announcements ---

    pub fn add_announcement(&self, a: &NewAnnouncement) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO announcements (text, level, starts_at, ends_at) VALUES (?1, ?2, ?3, ?4)",
            params![
                a.text,
                a.level.as_str(),
                ts_opt(&a.starts_at),
                ts_opt(&a.ends_at)
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn update_announcement(&self, id: i64, a: &NewAnnouncement) -> Result<()> {
        let n = self.conn.execute(
            "UPDATE announcements SET text = ?1, level = ?2, starts_at = ?3, ends_at = ?4
             WHERE id = ?5",
            params![
                a.text,
                a.level.as_str(),
                ts_opt(&a.starts_at),
                ts_opt(&a.ends_at),
                id
            ],
        )?;
        check_found(n, "ogłoszenie", id)
    }

    pub fn delete_announcement(&self, id: i64) -> Result<()> {
        let n = self
            .conn
            .execute("DELETE FROM announcements WHERE id = ?1", params![id])?;
        check_found(n, "ogłoszenie", id)
    }

    pub fn announcements(&self) -> Result<Vec<Announcement>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, text, level, starts_at, ends_at FROM announcements ORDER BY id")?;
        let rows = stmt.query_map([], |r| {
            Ok(Announcement {
                id: r.get(0)?,
                data: NewAnnouncement {
                    text: r.get(1)?,
                    level: get_level(r, 2)?,
                    starts_at: get_dt_opt(r, 3)?,
                    ends_at: get_dt_opt(r, 4)?,
                },
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    // --- links ---

    pub fn add_link(&self, label: &str, url: &str, position: i64) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO links (label, url, position) VALUES (?1, ?2, ?3)",
            params![label, url, position],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn update_link(&self, id: i64, label: &str, url: &str, position: i64) -> Result<()> {
        let n = self.conn.execute(
            "UPDATE links SET label = ?1, url = ?2, position = ?3 WHERE id = ?4",
            params![label, url, position, id],
        )?;
        check_found(n, "link", id)
    }

    pub fn delete_link(&self, id: i64) -> Result<()> {
        let n = self
            .conn
            .execute("DELETE FROM links WHERE id = ?1", params![id])?;
        check_found(n, "link", id)
    }

    pub fn links(&self) -> Result<Vec<Link>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, label, url, position FROM links ORDER BY position, id")?;
        let rows = stmt.query_map([], |r| {
            Ok(Link {
                id: r.get(0)?,
                label: r.get(1)?,
                url: r.get(2)?,
                position: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    // --- backup ---

    /// Online backup via the SQLite backup API; overwrites `dest`.
    pub fn backup_to(&self, dest: &Path) -> Result<()> {
        let mut dst = Connection::open(dest)?;
        let backup = rusqlite::backup::Backup::new(&self.conn, &mut dst)?;
        backup.run_to_completion(256, Duration::from_millis(10), None)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::*;
    use chrono::{DateTime, TimeZone, Utc};
    use tempfile::TempDir;

    fn t(h: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2027, 1, 15, h, 0, 0).unwrap()
    }

    fn gev(uid: &str, title: &str) -> GoogleEvent {
        GoogleEvent {
            uid: uid.into(),
            recurrence_id: None,
            title: title.into(),
            starts_at: t(8),
            ends_at: Some(t(10)),
            all_day: false,
            location: Some("B5".into()),
            description: None,
        }
    }

    fn extra(title: &str) -> NewExtraEvent {
        NewExtraEvent {
            title: title.into(),
            starts_at: t(9),
            ends_at: None,
            all_day: true,
            location: None,
            description: Some("opis".into()),
        }
    }

    fn user_version(db: &Db) -> i64 {
        db.conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap()
    }

    #[test]
    fn group_override_upsert_and_delete() {
        use crate::groups::GroupRange;
        let db = Db::open_in_memory().unwrap();
        db.set_group_override("u1", Some(GroupRange { from: 5, to: 8 }))
            .unwrap();
        db.set_group_override("u1", None).unwrap();
        let all = db.group_overrides().unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].google_uid, "u1");
        assert_eq!(all[0].groups, None);
        db.set_group_override("u2", Some(GroupRange { from: 3, to: 3 }))
            .unwrap();
        assert_eq!(
            db.group_overrides().unwrap()[1].groups,
            Some(GroupRange { from: 3, to: 3 })
        );
        assert!(db.delete_group_override("u1").unwrap());
        assert!(!db.delete_group_override("u1").unwrap());
        assert_eq!(db.group_overrides().unwrap().len(), 1);
    }

    #[test]
    fn migrations_are_idempotent() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("t.db");
        let v1 = user_version(&Db::open(&path).unwrap());
        let db = Db::open(&path).unwrap();
        assert_eq!(user_version(&db), v1);
        assert!(v1 >= 1);
        assert_eq!(db.sync_state().unwrap(), SyncState::default());
    }

    #[test]
    fn replace_google_events_replaces_whole_set() {
        let mut db = Db::open_in_memory().unwrap();
        db.replace_google_events(&[gev("a", "A"), gev("b", "B")], "raw1", None, None, t(1))
            .unwrap();
        assert_eq!(db.google_events().unwrap().len(), 2);
        db.replace_google_events(&[gev("c", "C")], "raw2", Some("\"e1\""), Some("lm"), t(2))
            .unwrap();
        let evs = db.google_events().unwrap();
        assert_eq!(evs.len(), 1);
        assert_eq!(evs[0], gev("c", "C"));
        let s = db.sync_state().unwrap();
        assert_eq!(s.last_success_at, Some(t(2)));
        assert_eq!(s.etag.as_deref(), Some("\"e1\""));
        assert_eq!(s.last_modified.as_deref(), Some("lm"));
    }

    #[test]
    fn sync_error_keeps_events() {
        let mut db = Db::open_in_memory().unwrap();
        db.replace_google_events(&[gev("a", "A")], "raw", None, None, t(1))
            .unwrap();
        db.record_sync_error("boom", t(2)).unwrap();
        assert_eq!(db.google_events().unwrap().len(), 1);
        let s = db.sync_state().unwrap();
        assert_eq!(s.last_success_at, Some(t(1)));
        assert_eq!(s.last_error.as_deref(), Some("boom"));
        assert_eq!(s.last_error_at, Some(t(2)));
    }

    #[test]
    fn not_modified_sets_success_and_clears_error() {
        let mut db = Db::open_in_memory().unwrap();
        db.replace_google_events(&[], "raw", Some("e"), None, t(1))
            .unwrap();
        db.record_sync_error("boom", t(2)).unwrap();
        db.record_sync_not_modified(t(3)).unwrap();
        let s = db.sync_state().unwrap();
        assert_eq!(s.last_success_at, Some(t(3)));
        assert_eq!(s.last_error, None);
        assert_eq!(s.etag.as_deref(), Some("e"));
    }

    #[test]
    fn extra_event_crud_roundtrip() {
        let db = Db::open_in_memory().unwrap();
        let e = extra("Kolokwium");
        let id = db.add_extra_event(&e).unwrap();
        let list = db.extra_events().unwrap();
        assert_eq!(
            list,
            vec![ExtraEvent {
                id,
                data: e.clone()
            }]
        );
        db.update_extra_event(id, &extra("Poprawka")).unwrap();
        assert_eq!(db.extra_events().unwrap()[0].data.title, "Poprawka");
        db.delete_extra_event(id).unwrap();
        assert!(db.extra_events().unwrap().is_empty());
    }

    #[test]
    fn note_and_announcement_roundtrip() {
        let db = Db::open_in_memory().unwrap();
        let nid = db.add_note("uid-1", "sala zmieniona").unwrap();
        db.update_note(nid, "sala 12").unwrap();
        assert_eq!(
            db.notes().unwrap(),
            vec![Note {
                id: nid,
                google_uid: "uid-1".into(),
                text: "sala 12".into()
            }]
        );
        db.delete_note(nid).unwrap();
        assert!(db.notes().unwrap().is_empty());

        let a = NewAnnouncement {
            text: "Uwaga".into(),
            level: Level::Warning,
            starts_at: Some(t(1)),
            ends_at: None,
        };
        let aid = db.add_announcement(&a).unwrap();
        assert_eq!(
            db.announcements().unwrap(),
            vec![Announcement {
                id: aid,
                data: a.clone()
            }]
        );
        let b = NewAnnouncement {
            level: Level::Info,
            ..a
        };
        db.update_announcement(aid, &b).unwrap();
        assert_eq!(db.announcements().unwrap()[0].data.level, Level::Info);
        db.delete_announcement(aid).unwrap();
        assert!(db.announcements().unwrap().is_empty());
    }

    #[test]
    fn update_missing_returns_not_found() {
        let db = Db::open_in_memory().unwrap();
        assert!(matches!(
            db.update_note(999, "x"),
            Err(StoreError::NotFound("dopisek", 999))
        ));
        assert!(matches!(
            db.delete_extra_event(1),
            Err(StoreError::NotFound("termin", 1))
        ));
        assert!(matches!(
            db.delete_announcement(2),
            Err(StoreError::NotFound("ogłoszenie", 2))
        ));
        assert!(matches!(
            db.update_link(3, "a", "b", 0),
            Err(StoreError::NotFound("link", 3))
        ));
    }

    #[test]
    fn links_are_ordered_by_position_then_id() {
        let db = Db::open_in_memory().unwrap();
        let a = db.add_link("a", "https://a", 2).unwrap();
        let b = db.add_link("b", "https://b", 1).unwrap();
        let c = db.add_link("c", "https://c", 2).unwrap();
        let ids: Vec<i64> = db.links().unwrap().iter().map(|l| l.id).collect();
        assert_eq!(ids, vec![b, a, c]);
    }

    #[test]
    fn backup_produces_readable_copy() {
        let dir = TempDir::new().unwrap();
        let db = Db::open(&dir.path().join("src.db")).unwrap();
        db.add_extra_event(&extra("X")).unwrap();
        let dest = dir.path().join("copy.db");
        db.backup_to(&dest).unwrap();
        db.backup_to(&dest).unwrap(); // overwrites
        let copy = Db::open(&dest).unwrap();
        assert_eq!(copy.extra_events().unwrap(), db.extra_events().unwrap());
    }

    #[test]
    fn concurrent_writer_does_not_lock_reader() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("c.db");
        let writer = Db::open(&path).unwrap();
        let reader = Db::open(&path).unwrap();
        let w = std::thread::spawn(move || {
            for i in 0..200 {
                writer.add_extra_event(&extra(&format!("e{i}"))).unwrap();
            }
        });
        let r = std::thread::spawn(move || {
            for _ in 0..200 {
                reader.extra_events().unwrap();
            }
        });
        w.join().unwrap();
        r.join().unwrap();
    }
}
