mod ops;

use anyhow::Context;
use squid_crm_api::{app, AppState};
use squid_crm_core::Config;
use squid_crm_db::Db;

// The retention and ops subcommands print reports on stdout; logs go to stderr.
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let telemetry =
        squid_crm_api::telemetry::start("squid-crm", env!("CARGO_PKG_VERSION"), "info")?;
    let ended = run().await;
    if let Err(e) = &ended {
        tracing::error!(error = format!("{e:#}"), "stopped by an error");
    }
    telemetry.stop().await;
    match ended? {
        0 => Ok(()),
        code => std::process::exit(code),
    }
}

/// Answers with the exit code.
async fn run() -> anyhow::Result<i32> {
    let config = Config::from_env().map_err(anyhow::Error::msg)?;

    let db = Db::connect(&config.database_url, 20)
        .await
        .context("failed to connect to PostgreSQL")?;
    db.migrate()
        .await
        .context("failed to apply core migrations")?;
    let migrated = db
        .migrate_workspaces()
        .await
        .context("failed to migrate workspaces")?;
    if migrated > 0 {
        tracing::info!(workspaces = migrated, "workspace schemas migrated");
    }

    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("retention") => {
            retention(&db, &args[1..]).await?;
            return Ok(0);
        }
        Some(
            cmd @ ("backup" | "restore" | "config-export" | "config-import" | "privacy-check"
            | "schedule"),
        ) => {
            return ops::run(&db.pool, &config.database_url, cmd, &args[1..]).await;
        }
        _ => {}
    }

    let bind_addr = config.bind_addr.clone();
    let state = AppState::new(db, config);
    tokio::spawn(squid_crm_api::run_webhook_replay_worker(state.clone()));
    tokio::spawn(squid_crm_api::run_maintenance_worker(state.clone()));
    tokio::spawn(squid_crm_api::run_job_worker(state.clone()));
    tokio::spawn(squid_crm_api::run_automation_worker(state.clone()));

    let listener = tokio::net::TcpListener::bind(&bind_addr)
        .await
        .with_context(|| format!("failed to bind {bind_addr}"))?;

    tracing::info!(addr = %bind_addr, "squid-crm-server listening");

    // Connect info gives handlers the peer address (the credential limiter
    // keys on it).
    axum::serve(
        listener,
        app(state).into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await
    .context("server error")?;

    Ok(0)
}

/// `squid-crm-server retention [--dry-run] [plan.json]`: apply a PyPrivacyCore
/// retention-plan.v1 (stdin by default) and print counts as JSON.
async fn retention(db: &Db, args: &[String]) -> anyhow::Result<()> {
    use std::io::Read;
    let dry_run = args.iter().any(|a| a == "--dry-run");
    let text = match args.iter().find(|a| !a.starts_with("--")) {
        Some(path) => std::fs::read_to_string(path).with_context(|| format!("reading {path}"))?,
        None => {
            let mut buf = String::new();
            std::io::stdin().read_to_string(&mut buf)?;
            buf
        }
    };
    let plan: squid_crm_db::retention::Plan =
        serde_json::from_str(&text).context("not a retention-plan.v1 JSON document")?;
    if let Err(e) = squid_crm_db::retention::validate(&plan) {
        eprintln!("error: {e}");
        std::process::exit(2);
    }
    let results = db.apply_retention_plan(&plan, dry_run).await?;
    let report = serde_json::json!({
        "schema": "retention-run.v1",
        "repository": "Squid-CRM",
        "dry_run": dry_run,
        "at": chrono::Utc::now(),
        "results": results,
    });
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut signal) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            signal.recv().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }

    tracing::info!("shutdown signal received");
}
