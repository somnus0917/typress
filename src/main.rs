use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

use tracing_subscriber::EnvFilter;
use typress::config::Config;

fn main() -> anyhow::Result<()> {
    let first_arg = std::env::args().nth(1);
    if first_arg.as_deref() == Some("--healthcheck") {
        std::process::exit(run_healthcheck());
    }
    if first_arg.as_deref() == Some("--compile-worker") {
        std::process::exit(typress::typst_engine::worker::run_compile_worker_main());
    }

    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(run_server())
}

fn run_healthcheck() -> i32 {
    let bind_addr = std::env::var("BIND_ADDR").unwrap_or_else(|_| "0.0.0.0:3000".to_string());
    let port = bind_addr
        .rsplit_once(':')
        .and_then(|(_, p)| p.trim().parse::<u16>().ok())
        .unwrap_or(3000);
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let timeout = Duration::from_secs(2);

    let Ok(mut stream) = TcpStream::connect_timeout(&addr, timeout) else {
        return 1;
    };
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));

    let req = "GET /healthz HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n";
    if stream.write_all(req.as_bytes()).is_err() {
        return 1;
    }

    let mut buf = [0u8; 64];
    let Ok(n) = stream.read(&mut buf) else {
        return 1;
    };
    if n == 0 {
        return 1;
    }

    let head = &buf[..n];
    if head.starts_with(b"HTTP/1.1 200") || head.starts_with(b"HTTP/1.0 200") {
        0
    } else {
        1
    }
}

async fn run_server() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("typress=info,tower_http=info")),
        )
        .init();

    let mut config = Config::from_env()?;
    if config.compile_worker_exe.is_none() {
        config.compile_worker_exe = std::env::current_exe().ok();
    }
    let state = typress::bootstrap(&config).await?;
    let pool = state.pool.clone();
    let cleanup_pool = state.pool.clone();
    let cleanup_task = tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(3600));
        // Skip immediate tick because bootstrap() already purged on startup.
        interval.tick().await;
        loop {
            interval.tick().await;
            if let Err(err) = typress::db::queries::purge_expired_sessions(&cleanup_pool).await {
                tracing::warn!(error = %err, "Periodic expired session purge failed");
            }
            if let Err(err) =
                typress::db::queries::purge_expired_preview_tokens(&cleanup_pool).await
            {
                tracing::warn!(error = %err, "Periodic expired preview token purge failed");
            }
        }
    });

    let app = typress::build_app(state);

    let listener = tokio::net::TcpListener::bind(&config.bind_addr).await?;
    tracing::info!(addr = %config.bind_addr, "TyPress listening");

    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await?;

    cleanup_task.abort();
    tracing::info!("Shutting down database pool");
    pool.close().await;
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        if let Err(err) = tokio::signal::ctrl_c().await {
            tracing::error!(error = %err, "Failed to install Ctrl+C handler");
        }
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut stream) => {
                stream.recv().await;
            }
            Err(err) => {
                tracing::error!(error = %err, "Failed to install SIGTERM handler");
                std::future::pending::<()>().await;
            }
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {
            tracing::info!("Received Ctrl+C, initiating graceful shutdown");
        }
        _ = terminate => {
            tracing::info!("Received SIGTERM, initiating graceful shutdown");
        }
    }
}
