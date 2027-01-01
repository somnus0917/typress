use tracing_subscriber::EnvFilter;
use typress::config::Config;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("typress=info,tower_http=info")),
        )
        .init();

    let config = Config::from_env()?;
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
