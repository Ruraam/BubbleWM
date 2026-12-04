use anyhow::{Result, anyhow};
use tracing_subscriber::EnvFilter;

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();
    let mut args = std::env::args().skip(1);
    let status = args
        .next()
        .ok_or_else(|| anyhow!("missing greeter status"))?;
    bubblewm::greeter::run(&status, &args.collect::<Vec<_>>())
}
