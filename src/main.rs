mod auth;
mod cache;
mod cli;
mod config;
mod flatten;
mod refparse;
mod routes;

use std::sync::Arc;

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .with_writer(std::io::stderr)
        .init();

    let cfg = match config::Config::from_env() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("pass-bridge: {e}");
            std::process::exit(2);
        }
    };
    if std::env::var("PROTON_PASS_PERSONAL_ACCESS_TOKEN").is_err() {
        tracing::warn!(
            "PROTON_PASS_PERSONAL_ACCESS_TOKEN is not set; login will fail unless a session already exists"
        );
    }

    let cfg = Arc::new(cfg);
    let cli = Arc::new(cli::PassCli::new(
        cfg.cli_path.clone(),
        cfg.cli_timeout,
        cfg.cli_concurrency,
    ));
    let state = routes::AppState {
        cli: cli.clone(),
        cache: Arc::new(cache::Cache::new(cfg.cache_ttl)),
        cfg: cfg.clone(),
        ready: Arc::new(tokio::sync::Mutex::new(None)),
    };

    tokio::spawn(async move {
        match cli.login().await {
            Ok(()) => tracing::info!("pass-cli login succeeded"),
            Err(e) => tracing::warn!("startup pass-cli login failed: {e}"),
        }
    });

    let listener = match tokio::net::TcpListener::bind(&cfg.listen_addr).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("pass-bridge: bind {}: {e}", cfg.listen_addr);
            std::process::exit(2);
        }
    };
    let addr = listener.local_addr().expect("listener has a local addr");
    println!("pass-bridge listening on {addr}");

    axum::serve(listener, routes::router(state))
        .with_graceful_shutdown(shutdown_signal())
        .await
        .expect("server error");
}

async fn shutdown_signal() {
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .expect("install SIGTERM handler");
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {},
        _ = term.recv() => {},
    }
}
