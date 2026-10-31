//! `buro-relay` binary. Listens on `BURO_RELAY_ADDR` (default
//! `127.0.0.1:8787`). In production put it behind TLS (Caddy, Fly.io,
//! a load balancer) so phones connect with `wss://`.

use buro_relay::{router, Config, Relay};

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "buro_relay=info".into()),
        )
        .init();
    let addr = std::env::var("BURO_RELAY_ADDR").unwrap_or_else(|_| "127.0.0.1:8787".into());
    let listener = match tokio::net::TcpListener::bind(&addr).await {
        Ok(l) => l,
        Err(e) => {
            tracing::error!(%addr, error = %e, "could not listen");
            std::process::exit(1);
        }
    };
    tracing::info!(%addr, "BURO relay listening");
    let app = router(Relay::new(Config::default()));
    let shutdown = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    if let Err(e) = axum::serve(listener, app)
        .with_graceful_shutdown(shutdown)
        .await
    {
        tracing::error!(error = %e, "relay stopped");
        std::process::exit(1);
    }
}
