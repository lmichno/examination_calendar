//! Periodic conditional sync of the Google iCal feed into the store.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use anyhow::{Context, anyhow};
use chrono::{DateTime, Utc};
use chrono_tz::Tz;
use reqwest::StatusCode;
use reqwest::header::{ETAG, IF_MODIFIED_SINCE, IF_NONE_MATCH, LAST_MODIFIED};

use crate::store::SharedDb;

#[derive(Default)]
pub struct Metrics {
    pub sync_errors_total: AtomicU64,
}

#[derive(Debug)]
pub enum SyncOutcome {
    Updated { events: usize, skipped: usize },
    NotModified,
}

pub struct Syncer {
    client: reqwest::Client,
    url: String,
    db: SharedDb,
    metrics: Arc<Metrics>,
    tz: Tz,
    allow_empty: bool,
}

impl Syncer {
    /// `tz` is the default zone for feed times without a zone of their own.
    pub fn new(url: String, db: SharedDb, metrics: Arc<Metrics>, tz: Tz) -> Syncer {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .user_agent(concat!("terminy/", env!("CARGO_PKG_VERSION")))
            .build()
            .expect("static reqwest client config is valid");
        Syncer {
            client,
            url,
            db,
            metrics,
            tz,
            allow_empty: false,
        }
    }

    /// Accept an empty feed even when the store holds events (intentional clearing).
    pub fn allow_empty(mut self, allow: bool) -> Syncer {
        self.allow_empty = allow;
        self
    }

    /// One conditional fetch. Any failure is recorded in the store and metrics, and returned.
    pub async fn sync_once(&self, now: DateTime<Utc>) -> anyhow::Result<SyncOutcome> {
        match self.fetch_and_store(now).await {
            Ok(outcome) => Ok(outcome),
            Err(e) => {
                self.metrics
                    .sync_errors_total
                    .fetch_add(1, Ordering::Relaxed);
                let msg = format!("{e:#}");
                // Guard is scoped to this block; never held across an await.
                let recorded = {
                    let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
                    db.record_sync_error(&msg, now)
                };
                if let Err(se) = recorded {
                    tracing::warn!(error = %se, "failed to record sync error");
                }
                Err(e)
            }
        }
    }

    async fn fetch_and_store(&self, now: DateTime<Utc>) -> anyhow::Result<SyncOutcome> {
        let state = {
            let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
            db.sync_state().context("reading sync state")?
        };

        let mut req = self.client.get(&self.url);
        if let Some(etag) = &state.etag {
            req = req.header(IF_NONE_MATCH, etag);
        }
        if let Some(lm) = &state.last_modified {
            req = req.header(IF_MODIFIED_SINCE, lm);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| anyhow!("request failed: {}", e.without_url()))?;

        let status = resp.status();
        if status == StatusCode::NOT_MODIFIED {
            let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
            db.record_sync_not_modified(now)
                .context("recording not-modified")?;
            return Ok(SyncOutcome::NotModified);
        }
        if status != StatusCode::OK {
            return Err(anyhow!("HTTP {}", status.as_u16()));
        }

        let header_str = |name| {
            resp.headers()
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned)
        };
        let etag = header_str(ETAG);
        let last_modified = header_str(LAST_MODIFIED);
        let body = resp
            .text()
            .await
            .map_err(|e| anyhow!("reading body failed: {}", e.without_url()))?;

        let parsed = crate::ics_import::parse_feed(&body, now, self.tz)?;
        if parsed.skipped > 0 {
            tracing::warn!(skipped = parsed.skipped, "feed events skipped");
        }
        let events = parsed.events.len();
        let skipped = parsed.skipped;
        {
            let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
            // An empty result over stored events is more likely a broken feed than a real wipe.
            if events == 0 && !self.allow_empty {
                let previous = db.google_events().context("reading stored events")?.len();
                if previous > 0 {
                    return Err(anyhow!("feed is empty, previously {previous} events"));
                }
            }
            db.replace_google_events(
                &parsed.events,
                &body,
                etag.as_deref(),
                last_modified.as_deref(),
                now,
            )
            .context("storing events")?;
        }
        Ok(SyncOutcome::Updated { events, skipped })
    }

    /// Sync immediately, then every `interval`. Errors are logged and counted; the loop continues.
    pub async fn run(self, interval: Duration) {
        let mut ticker = tokio::time::interval(interval);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticker.tick().await;
            match self.sync_once(Utc::now()).await {
                // Updates are rare, so they are logged at info (the CI smoke test relies on it).
                Ok(outcome @ SyncOutcome::Updated { .. }) => tracing::info!(?outcome, "sync ok"),
                Ok(outcome) => tracing::debug!(?outcome, "sync ok"),
                Err(e) => tracing::warn!(error = %format!("{e:#}"), "sync failed"),
            }
        }
    }
}
