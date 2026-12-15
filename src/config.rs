//! Runtime configuration read from environment variables.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::Context;

#[derive(Debug, Clone)]
pub struct Config {
    pub ics_url: Option<String>,
    pub database_path: PathBuf,
    pub port: u16,
    pub sync_interval: Duration,
    pub public_url: String,
    pub tz: chrono_tz::Tz,
    pub site_title: String,
}

impl Config {
    pub fn from_env() -> anyhow::Result<Config> {
        let map: HashMap<String, String> = std::env::vars().collect();
        Config::from_map(&map)
    }

    pub fn from_map(m: &HashMap<String, String>) -> anyhow::Result<Config> {
        let get = |k: &str| m.get(k).map(|v| v.trim()).filter(|v| !v.is_empty());

        let port = match get("PORT") {
            Some(v) => v
                .parse::<u16>()
                .with_context(|| format!("PORT={v:?} is not a valid port"))?,
            None => 8080,
        };
        let sync_secs = match get("SYNC_INTERVAL") {
            Some(v) => v
                .parse::<u64>()
                .with_context(|| format!("SYNC_INTERVAL={v:?} is not a number of seconds"))?,
            None => 300,
        };
        anyhow::ensure!(sync_secs > 0, "SYNC_INTERVAL must be greater than 0");
        let tz_name = get("TZ_NAME").unwrap_or("Europe/Warsaw");
        let tz: chrono_tz::Tz = tz_name
            .parse()
            .map_err(|e| anyhow::anyhow!("TZ_NAME={tz_name:?} is not a known timezone: {e}"))?;

        Ok(Config {
            ics_url: get("ICS_URL").map(str::to_string),
            database_path: PathBuf::from(get("DATABASE_PATH").unwrap_or("/data/terminy.db")),
            port,
            sync_interval: Duration::from_secs(sync_secs),
            public_url: get("PUBLIC_URL")
                .unwrap_or("https://terminy.pamelo.pl")
                .trim_end_matches('/')
                .to_string(),
            tz,
            site_title: get("SITE_TITLE").unwrap_or("Terminy").to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_map_applies_defaults() {
        let c = Config::from_map(&HashMap::new()).unwrap();
        assert_eq!(c.port, 8080);
        assert_eq!(c.sync_interval, Duration::from_secs(300));
        assert_eq!(c.database_path, PathBuf::from("/data/terminy.db"));
        assert_eq!(c.tz, chrono_tz::Europe::Warsaw);
        assert_eq!(c.ics_url, None);
        assert_eq!(c.public_url, "https://terminy.pamelo.pl");
        assert_eq!(c.site_title, "Terminy");
    }

    #[test]
    fn from_map_reads_values() {
        let m: HashMap<String, String> = [
            ("ICS_URL", "https://example.com/a.ics"),
            ("PORT", "9000"),
            ("SYNC_INTERVAL", "60"),
            ("DATABASE_PATH", "/tmp/x.db"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        let c = Config::from_map(&m).unwrap();
        assert_eq!(c.ics_url.as_deref(), Some("https://example.com/a.ics"));
        assert_eq!(c.port, 9000);
        assert_eq!(c.sync_interval, Duration::from_secs(60));
    }

    #[test]
    fn from_map_rejects_bad_port() {
        let m = HashMap::from([("PORT".to_string(), "abc".to_string())]);
        assert!(Config::from_map(&m).is_err());
    }

    #[test]
    fn from_map_rejects_unknown_tz() {
        let m = HashMap::from([("TZ_NAME".to_string(), "Mars/Olympus".to_string())]);
        assert!(Config::from_map(&m).is_err());
    }
}
