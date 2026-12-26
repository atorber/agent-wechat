use anyhow::{Context, Result};
use apps_service::{
    apps::registered_apps,
    build_router_with_runtime,
    core::{crypto::MasterCipher, db::DbPool, llm::LiveLlmService},
    ServiceRuntimeOptions,
};
use clap::Parser;
use serde::Deserialize;
use serde_json::json;
use std::{io::Write, path::PathBuf, sync::Arc};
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

    /// Read a JSON bootstrap object (`{"token":"...","masterKey":"..."}`) from
    /// standard input (first line). Closing standard input also shuts down.
    #[arg(long, conflicts_with_all = ["token", "token_stdin"])]
    bootstrap_stdin: bool,

    /// Optional 64-char hex AES-256-GCM master key for encrypting stored secrets.
    #[arg(long, env = "APPS_SERVICE_MASTER_KEY")]
    master_key: Option<String>,

    /// Optional Access-Control-Allow-Origin value for browser deployments; a
    /// comma-separated list allows several origins (for example
    /// http://127.0.0.1:5173,http://127.0.0.1:5174).
    #[arg(long, env = "APPS_SERVICE_CORS_ORIGIN")]
    cors_origin: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BootstrapPayload {
    #[serde(default)]
    token: Option<String>,
    #[serde(default)]
    master_key: Option<String>,
}

fn non_empty(value: Option<String>) -> Option<String> {
    value
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

async fn read_stdin_line() -> Result<String> {
    let mut stdin = tokio::io::BufReader::new(tokio::io::stdin());
    let mut line = String::new();
    stdin
        .read_line(&mut line)
        .await
        .context("read bootstrap line from stdin")?;
    Ok(line)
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
    let (token, bootstrap_master_key) = if args.bootstrap_stdin {
        let line = read_stdin_line().await?;
        let payload: BootstrapPayload =
            serde_json::from_str(line.trim()).context("parse bootstrap JSON from stdin")?;
        (non_empty(payload.token), non_empty(payload.master_key))
    } else if args.token_stdin {
        let line = read_stdin_line().await?;
        (non_empty(Some(line)), None)
    } else {
        (non_empty(args.token.clone()), None)
    };
    let master_key = bootstrap_master_key.or_else(|| non_empty(args.master_key.clone()));
    let cipher = match master_key {
        Some(hex) => Arc::new(MasterCipher::from_hex(&hex)?),
        None => Arc::new(MasterCipher::disabled()),
    };

    let db_path = args.data_dir.join("apps.db");
    let db = DbPool::open(&db_path)?;
    let llm = Arc::new(LiveLlmService::new(db.clone(), cipher.clone()));
    let router = build_router_with_runtime(
        registered_apps(),
        db,
        ServiceRuntimeOptions {
            data_dir: args.data_dir.clone(),
            token,
            cors_origin: args.cors_origin,
            cipher,
            llm,
        },
    )?;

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

    let watch_stdin = args.token_stdin || args.bootstrap_stdin;
    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown_signal(watch_stdin))
        .await
        .context("serve apps-service")?;
    Ok(())
}
