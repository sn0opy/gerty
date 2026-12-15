#![forbid(unsafe_code)]

mod cli;

use anyhow::Result;
use cli::Command;
use gerty::config::{self, Config};
use tracing::warn;
use tracing_subscriber::filter::{LevelFilter, Targets};
use tracing_subscriber::prelude::*;

#[tokio::main]
async fn main() -> Result<()> {
    init_logging();
    match cli::parse(std::env::args().skip(1))? {
        Command::Help => println!("{}", cli::HELP),
        Command::Version => println!("gerty {}", env!("CARGO_PKG_VERSION")),
        Command::ExampleConfig => print!("{}", config::EXAMPLE),
        Command::Check(path) => {
            Config::load(&path)?;
            println!("configuration OK");
        }
        Command::Run(path) => {
            let config = Config::load(&path)?;
            gerty::app::run(path, config).await?;
        }
    }
    Ok(())
}

/// `RUST_LOG` takes a default level and per-module levels, e.g. `info,gerty::dhcp=debug`.
fn init_logging() {
    let env = std::env::var("RUST_LOG").unwrap_or_default();
    let parsed = env.parse::<Targets>();
    let filter = match &parsed {
        Ok(targets) if !env.is_empty() => targets.clone(),
        _ => Targets::new().with_default(LevelFilter::INFO),
    };
    tracing_subscriber::registry()
        .with(tracing_subscriber::fmt::layer())
        .with(filter)
        .init();
    if let Err(e) = parsed {
        warn!("ignoring RUST_LOG={env}: {e}");
    }
}
