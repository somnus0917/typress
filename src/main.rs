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
    let app = typress::build_app(state);

    let listener = tokio::net::TcpListener::bind(&config.bind_addr).await?;
    tracing::info!(addr = %config.bind_addr, "TyPress listening");

    axum::serve(listener, app).await?;
    Ok(())
}
