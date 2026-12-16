use std::future::{Future, IntoFuture};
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
use tokio::task::JoinHandle;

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
    let sync_task = tokio::spawn(
        Syncer::new(url, state.db.clone(), state.metrics.clone(), tz).run(sync_interval),
    );
    tracing::info!(port, "listening");
    let server = axum::serve(listener, web::router(state))
        .with_graceful_shutdown(shutdown.wait())
        .into_future();
    run_until_exit(server, sync_task).await?;
    tracing::info!("shutdown complete");
    Ok(())
}

/// Runs the server until it stops (graceful shutdown: `Ok`). The sync task never ends on its own, so
/// if it ends or panics the process fails and Docker restarts it, instead of serving stale data silently.
async fn run_until_exit<S>(server: S, mut sync_task: JoinHandle<()>) -> anyhow::Result<()>
where
    S: Future<Output = std::io::Result<()>>,
{
    tokio::select! {
        res = server => {
            sync_task.abort();
            res.context("server error")
        }
        res = &mut sync_task => {
            let err = match res {
                Ok(()) => anyhow::anyhow!("sync task ended unexpectedly"),
                Err(e) => anyhow::Error::new(e).context("sync task failed"),
            };
            tracing::error!(error = %format!("{err:#}"), "sync task died, exiting");
            Err(err)
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn graceful_server_stop_is_ok() {
        let sync = tokio::spawn(std::future::pending::<()>());
        let server = async { Ok(()) };
        assert!(run_until_exit(server, sync).await.is_ok());
    }

    #[tokio::test]
    async fn panicking_sync_task_is_an_error() {
        let sync = tokio::spawn(async { panic!("boom") });
        let server = std::future::pending::<std::io::Result<()>>();
        let err = run_until_exit(server, sync).await.unwrap_err();
        assert!(format!("{err:#}").contains("sync task failed"), "{err:#}");
    }

    #[tokio::test]
    async fn finished_sync_task_is_an_error() {
        let sync = tokio::spawn(async {});
        let server = std::future::pending::<std::io::Result<()>>();
        let err = run_until_exit(server, sync).await.unwrap_err();
        assert!(format!("{err:#}").contains("ended unexpectedly"), "{err:#}");
    }

    #[tokio::test]
    async fn server_error_is_an_error() {
        let sync = tokio::spawn(std::future::pending::<()>());
        let server = async { Err(std::io::Error::other("bind")) };
        assert!(run_until_exit(server, sync).await.is_err());
    }
}
