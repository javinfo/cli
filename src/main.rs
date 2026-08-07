mod api;
mod cli;
mod commands;
mod config;
mod players;
mod serve;
mod util;

use clap::Parser;
use cli::{Cli, Commands};
use color_eyre::eyre::Result;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> Result<()> {
    color_eyre::install()?;
    let cli = Cli::parse();
    init_tracing(cli.verbose);

    match cli.command {
        Commands::Login(args) => commands::login::run(args)?,
        Commands::Movie(args) => commands::movie::run(args).await?,
        Commands::Serve(args) => commands::serve::run(args).await?,
        Commands::Open(args) => commands::open::run(args).await?,
        Commands::Status(args) => commands::status::run(args).await?,
    }

    Ok(())
}

fn init_tracing(verbose: u8) {
    let default = match verbose {
        0 => "info",
        1 => "debug",
        _ => "trace",
    };
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new(default));

    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .compact()
        .init();
}
