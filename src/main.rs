mod api;
mod cli;
mod commands;
mod config;
mod download;
mod nfo;
mod players;
mod serve;
mod util;

use clap::Parser;
use cli::{Cli, Commands};
use color_eyre::eyre::Result;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    install_error_hooks(cli.verbose);
    init_tracing(cli.verbose);

    if let Err(err) = dispatch(cli.command).await {
        report_error(&err, cli.verbose);
        std::process::exit(1);
    }
}

async fn dispatch(command: Commands) -> Result<()> {
    match command {
        Commands::Login(args) => commands::login::run(args),
        Commands::Movie(args) => commands::movie::run(args).await,
        Commands::Serve(args) => commands::serve::run(args).await,
        Commands::Open(args) => commands::open::run(args).await,
        Commands::Download(args) => commands::download::run(args).await,
        Commands::Status(args) => commands::status::run(args).await,
        Commands::Nfo(args) => commands::nfo::run(args).await,
        Commands::Query(args) => commands::query::run(args).await,
        Commands::Random(args) => commands::random::run(args).await,
        Commands::Idols(args) => commands::idols::run_list(args).await,
        Commands::Idol(args) => commands::idols::run_get(args).await,
        Commands::Discover(args) => commands::discover::run(args).await,
        Commands::Resolve(args) => commands::resolve::run(args).await,
        Commands::Analytics(args) => commands::analytics::run(args).await,
        Commands::Vision(args) => commands::vision::run(args).await,
        Commands::Stats(args) => commands::stats::run(args).await,
    }
}

/// Quiet hooks by default; location / env section only when debugging.
fn install_error_hooks(verbose: u8) {
    let debug = verbose > 0 || std::env::var_os("RUST_BACKTRACE").is_some();
    // Panic reports can still use color-eyre; recoverable CLI errors are printed
    // by `report_error` so users never see Location/Backtrace spam by default.
    let _ = color_eyre::config::HookBuilder::default()
        .display_env_section(debug)
        .display_location_section(debug)
        .install();
}

/// User-facing errors: one short line. Developer mode (`-v` / RUST_BACKTRACE): full report.
fn report_error(err: &color_eyre::Report, verbose: u8) {
    let debug = verbose > 0 || std::env::var_os("RUST_BACKTRACE").is_some();
    if debug {
        // `:?` uses color-eyre's rich formatter (location, chain, hints).
        eprintln!("{err:?}");
        return;
    }

    let mut chain = err.chain();
    if let Some(head) = chain.next() {
        eprintln!("error: {head}");
    }
    for cause in chain {
        eprintln!("  caused by: {cause}");
    }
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
        .with_writer(std::io::stderr)
        .with_target(false)
        .compact()
        .init();
}
