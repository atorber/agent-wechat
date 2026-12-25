use anyhow::{Context, Result};
use apps_service::{build_router_with_data_dir, core::db::DbPool};
use clap::Parser;
use serde_json::json;
use std::{io::Write, path::PathBuf};
use tokio::io::AsyncBufReadExt;
use tokio::net::TcpListener;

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

    /// Read the bearer token from standard input (first line) instead of the
    /// command line. Closing standard input also asks the service to shut down.
    #[arg(long, conflicts_with = "token")]
    token_stdin: bool,

    /// Optional Access-Control-Allow-Origin value for browser deployments; a
    /// comma-separated list allows several origins (for example
    /// http://127.0.0.1:5173,http://127.0.0.1:5174).
    #[arg(long, env = "APPS_SERVICE_CORS_ORIGIN")]
    cors_origin: Option<String>,
}

async fn shutdown_signal(watch_stdin: bool) {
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

    let stdin = async {
        if !watch_stdin {
            std::future::pending::<()>().await;
        }
        let mut stdin = tokio::io::stdin();
        let mut buf = [0u8; 256];
        loop {
            match tokio::io::AsyncReadExt::read(&mut stdin, &mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
        }
    };

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
        _ = stdin => {},
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    let token = if args.token_stdin {
        let mut stdin = tokio::io::BufReader::new(tokio::io::stdin());
        let mut line = String::new();
        stdin
            .read_line(&mut line)
            .await
            .context("read bearer token from stdin")?;
        let token = line.trim().to_string();
        (!token.is_empty()).then_some(token)
    } else {
        args.token.clone()
    };
    let db_path = args.data_dir.join("apps.db");
    let db = DbPool::open(&db_path)?;
    let router = build_router_with_data_dir(db, args.data_dir.clone(), token, args.cors_origin)?;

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

    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown_signal(args.token_stdin))
        .await
        .context("serve apps-service")?;
    Ok(())
}
