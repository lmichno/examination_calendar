use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Context;
use chrono::Utc;
use clap::{Parser, Subcommand};
use terminy::admin::{self, AdminCmd, CliError};
use terminy::config::Config;
use terminy::store::Db;
use terminy::sync::{Metrics, Syncer};
use terminy::web::{self, AppState};

/// Public exam calendar.
#[derive(Parser)]
#[command(name = "terminy", version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the web server and calendar sync
    Serve,
    /// Manage own data in the database
    #[command(subcommand)]
    Admin(AdminCmd),
    /// Check that the server responds (for container healthcheck)
    Healthcheck,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let cfg = match Config::from_env() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("Błąd konfiguracji: {e:#}");
            // Docker reserves exit code 2 for healthchecks: only 0 or 1 there.
            return ExitCode::from(if matches!(cli.command, Command::Healthcheck) {
                1
            } else {
                2
            });
        }
    };
    match cli.command {
        Command::Admin(cmd) => match admin::run(cmd, &cfg, Utc::now()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => fail(&e),
        },
        Command::Serve => {
            if cfg.ics_url.is_none() {
                eprintln!("Błąd: serve wymaga zmiennej ICS_URL (adres kanału iCal z Google)");
                return ExitCode::from(2);
            }
            match runtime().and_then(|rt| rt.block_on(serve(cfg))) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("Błąd: {e:#}");
                    ExitCode::FAILURE
                }
            }
        }
        Command::Healthcheck => match runtime().and_then(|rt| rt.block_on(healthcheck(&cfg))) {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => ExitCode::FAILURE,
        },
    }
}

fn fail(e: &CliError) -> ExitCode {
    eprintln!("Błąd: {e}");
    ExitCode::from(e.exit_code())
}

fn runtime() -> anyhow::Result<tokio::runtime::Runtime> {
    Ok(tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?)
}

async fn serve(cfg: Config) -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .json()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    // Signal handlers first, so a SIGTERM during startup is not lost.
    let shutdown = ShutdownSignals::install();
    let url = cfg.ics_url.clone().context("ICS_URL is required")?;
    let db = Arc::new(Mutex::new(
        Db::open(&cfg.database_path).context("opening database")?,
    ));
    let metrics = Arc::new(Metrics::default());

    let port = cfg.port;
    let sync_interval = cfg.sync_interval;
    let tz = cfg.tz;
    let state = AppState {
        db,
        cfg: Arc::new(cfg),
        metrics,
        clock: Arc::new(Utc::now),
    };
    let listener = tokio::net::TcpListener::bind(("0.0.0.0", port))
        .await
        .with_context(|| format!("binding 0.0.0.0:{port}"))?;
    tokio::spawn(Syncer::new(url, state.db.clone(), state.metrics.clone(), tz).run(sync_interval));
    tracing::info!(port, "listening");
    axum::serve(listener, web::router(state))
        .with_graceful_shutdown(shutdown.wait())
        .await?;
    tracing::info!("shutdown complete");
    Ok(())
}

struct ShutdownSignals {
    #[cfg(unix)]
    term: Option<tokio::signal::unix::Signal>,
}

impl ShutdownSignals {
    fn install() -> Self {
        #[cfg(unix)]
        {
            let term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                .inspect_err(|e| tracing::warn!(error = %e, "cannot install SIGTERM handler"))
                .ok();
            ShutdownSignals { term }
        }
        #[cfg(not(unix))]
        ShutdownSignals {}
    }

    async fn wait(self) {
        let ctrl_c = async {
            let _ = tokio::signal::ctrl_c().await;
        };
        #[cfg(unix)]
        let term = async {
            match self.term {
                Some(mut s) => {
                    s.recv().await;
                }
                None => std::future::pending::<()>().await,
            }
        };
        #[cfg(not(unix))]
        let term = std::future::pending::<()>();
        tokio::select! {
            () = ctrl_c => {},
            () = term => {},
        }
    }
}

async fn healthcheck(cfg: &Config) -> anyhow::Result<()> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(3))
        .build()?;
    let resp = client
        .get(format!("http://127.0.0.1:{}/healthz", cfg.port))
        .send()
        .await?;
    anyhow::ensure!(
        resp.status() == reqwest::StatusCode::OK,
        "status {}",
        resp.status()
    );
    Ok(())
}
