//! BubbleWM application entry point.

use anyhow::{Context, Result};
use bubblewm::config::{ConfigFiles, SESSION_CONFIG_ENV};
use tracing_subscriber::EnvFilter;

fn main() -> Result<()> {
    let files = ConfigFiles::for_current_compositor();
    // SAFETY: the compositor and its worker threads have not started.
    unsafe {
        if let Some(path) = files.session_path() {
            std::env::set_var(SESSION_CONFIG_ENV, path);
        } else {
            std::env::remove_var(SESSION_CONFIG_ENV);
        }
    }
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let config = files.load_at_startup()?;

    tracing::info!("BubbleWM {}", env!("CARGO_PKG_VERSION"));
    tracing::info!("Configured backend: {}", config.core.backend);
    tracing::info!("Configured layout: {}", config.core.layout);

    bubblewm::compositor::run(config).context("BubbleWM compositor failed")
}
