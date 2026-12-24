use anyhow::{Context, Result};
use apps_service::{build_service_with_data_dir, core::db::DbPool};
use clap::Parser;
use serde_json::json;
use std::{future::IntoFuture, io::Write, path::PathBuf, time::Duration};
use tokio::{net::TcpListener, sync::oneshot};

#[derive(Debug, Parser)]
#[command(
    name = "apps-service",
    version,
    about = "Standalone backend service for client-ui apps"
)]
struct Args {
    /// Interface address to bind.
    #[arg(long, env = "APPS_SERVICE_HOST", default_value = "127.0.0.1")]
    host: String,

    /// Port to listen on (0 selects an ephemeral port).
    #[arg(long, env = "APPS_SERVICE_PORT", default_value_t = 6180)]
    port: u16,

    /// Directory containing apps.db.
    #[arg(long, env = "APPS_SERVICE_DATA_DIR", default_value = "./data")]
    data_dir: PathBuf,

    /// Optional bearer token required on all /v1/* routes except /v1/health.
    #[arg(long, env = "APPS_SERVICE_TOKEN")]
    token: Option<String>,

    /// Optional Access-Control-Allow-Origin value for browser deployments; a
    /// comma-separated list allows several origins (for example
    /// http://127.0.0.1:5173,http://127.0.0.1:5174).
    #[arg(long, env = "APPS_SERVICE_CORS_ORIGIN")]
    cors_origin: Option<String>,
}

/// How long in-flight requests get to finish after a shutdown signal, before
/// the server future is dropped and the shutdown registry runs anyway. A daily
/// report generation can hold a request for minutes; whoever asked this
/// service to stop (the desktop app at quit) must not wait that long.
const REQUEST_GRACE_TIMEOUT: Duration = Duration::from_secs(5);

/// Resolves when the process is asked to stop, and reports that it happened
/// through `fired` so the caller can tell "signal received" from "server ended
/// on its own".
async fn shutdown_signal(fired: oneshot::Sender<()>) {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
    let _ = fired.send(());
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    let db_path = args.data_dir.join("apps.db");
    let db = DbPool::open(&db_path)?;
    let (router, shutdown) =
        build_service_with_data_dir(db, args.data_dir.clone(), args.token, args.cors_origin)?;

    let listener = TcpListener::bind((args.host.as_str(), args.port))
        .await
        .with_context(|| format!("bind {}:{}", args.host, args.port))?;
    let local_addr = listener.local_addr().context("read bound address")?;
    let ready = json!({
        "state": "ready",
        "endpoint": format!("http://{local_addr}"),
    });
    println!("{ready}");
    let _ = std::io::stdout().flush();

    let (fired_tx, fired_rx) = oneshot::channel();
    let server = axum::serve(listener, router)
        .with_graceful_shutdown(async move {
            // Either the signal arrives, or the server stops on its own and
            // this future is dropped before it ever resolves.
            let _ = fired_rx.await;
        })
        .into_future();
    tokio::pin!(server);
    let serve_error = tokio::select! {
        result = &mut server => result.context("serve apps-service").err(),
        _ = shutdown_signal(fired_tx) => {
            // Stop accepting new connections and let in-flight requests
            // finish, but only for a bounded time.
            tokio::select! {
                result = &mut server => result.context("serve apps-service").err(),
                _ = tokio::time::sleep(REQUEST_GRACE_TIMEOUT) => None,
            }
        }
    };
    // `shutdown.run()` is quick (bounded per child), so it needs no timeout.
    shutdown.run().await;
    if let Some(error) = serve_error {
        return Err(error);
    }
    Ok(())
}
