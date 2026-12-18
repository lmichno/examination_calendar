//! Domain types shared by the store, sync, rendering and CLI.

use chrono::{DateTime, Utc};
use serde::Serialize;

use crate::groups::GroupRange;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GoogleEvent {
    pub uid: String,
    pub recurrence_id: Option<String>,
    pub title: String,
    pub starts_at: DateTime<Utc>,
    pub ends_at: Option<DateTime<Utc>>,
    pub all_day: bool,
    pub location: Option<String>,
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NewExtraEvent {
    pub title: String,
    pub starts_at: DateTime<Utc>,
    pub ends_at: Option<DateTime<Utc>>,
    pub all_day: bool,
    pub location: Option<String>,
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ExtraEvent {
    pub id: i64,
    #[serde(flatten)]
    pub data: NewExtraEvent,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Note {
    pub id: i64,
    pub google_uid: String,
    pub text: String,
}

/// Manual group assignment for a Google event; `groups: None` means "for everyone".
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GroupOverride {
    pub google_uid: String,
    pub groups: Option<GroupRange>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Info,
    Warning,
}

impl Level {
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Info => "info",
            Level::Warning => "warning",
        }
    }

    pub fn parse(s: &str) -> Option<Level> {
        match s {
            "info" => Some(Level::Info),
            "warning" => Some(Level::Warning),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NewAnnouncement {
    pub text: String,
    pub level: Level,
    pub starts_at: Option<DateTime<Utc>>,
    pub ends_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Announcement {
    pub id: i64,
    #[serde(flatten)]
    pub data: NewAnnouncement,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Link {
    pub id: i64,
    pub label: String,
    pub url: String,
    pub position: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Default)]
pub struct SyncState {
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub last_success_at: Option<DateTime<Utc>>,
    pub last_error: Option<String>,
    pub last_error_at: Option<DateTime<Utc>>,
}
