use clap::{Parser, Subcommand};

/// javinfo CLI — search, streams, and local tools.
#[derive(Debug, Parser)]
#[command(
    name = "javinfo",
    version,
    about = "javinfo CLI — search, streams, and local tools",
    propagate_version = true
)]
pub struct Cli {
    /// Increase log verbosity (-v = debug, -vv = trace).
    #[arg(short, long, action = clap::ArgAction::Count, global = true)]
    pub verbose: u8,

    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Debug, Subcommand)]
pub enum Commands {
    /// Save your javinfo API key to local config.
    ///
    /// Key is stored at `$XDG_CONFIG_HOME/javinfo/config.toml` (usually
    /// `~/.config/javinfo/config.toml`). Prefer `x-javinfo-key` on API calls;
    /// never commit the file.
    Login(LoginArgs),

    /// Look up a title by DVD code via api.javinfo.dev.
    ///
    /// Defaults to provider `missav` (HLS streams in `result.extra.streams`).
    Movie(MovieArgs),

    /// LAN HLS re-stream daemon (session tokens).
    ///
    /// Run bare `serve` in the foreground, or use `serve open` / `open` to
    /// create a play URL. Daemon auto-starts on `open` when needed.
    Serve(ServeArgs),

    /// Ensure the serve daemon is up, resolve a title, print a local play URL.
    ///
    /// Alias for `javinfo serve open <code>`.
    Open(OpenArgs),

    /// Show local auth, configured players, and serve daemon status.
    Status(StatusArgs),
}

#[derive(Debug, Parser)]
pub struct StatusArgs {
    /// Print JSON instead of human text.
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Parser)]
pub struct LoginArgs {
    /// API key (`jvi_…`). If omitted, prompt (or use `JAVINFO_API_KEY`).
    #[arg(long = "api-key", env = "JAVINFO_API_KEY")]
    pub api_key: Option<String>,

    /// Skip scanning PATH for video clients (vlc, mpv, …).
    #[arg(long)]
    pub no_scan_players: bool,
}

#[derive(Debug, Parser)]
pub struct MovieArgs {
    /// DVD / product code (e.g. EBOD-391, SSIS-001).
    pub code: String,

    /// Provider pin (default: missav for streams).
    #[arg(long, default_value = "missav")]
    pub provider: Option<String>,

    /// Print full JSON response instead of human stream list.
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Parser)]
pub struct ServeArgs {
    /// TCP port to listen on (daemon).
    #[arg(short, long, env = "PORT", default_value_t = 8787, global = true)]
    pub port: u16,

    /// Prefer HLS variants with height ≤ this value (daemon default).
    #[arg(long, env = "MAX_HEIGHT", default_value_t = 1080, global = true)]
    pub max_height: u32,

    /// Bind address (default: all interfaces).
    #[arg(long, default_value = "0.0.0.0", global = true)]
    pub bind: String,

    /// Start the daemon in the background and exit when ready.
    #[arg(long)]
    pub daemon: bool,

    /// Internal: worker process entry (do not use directly).
    #[arg(long, hide = true)]
    pub background_worker: bool,

    #[command(subcommand)]
    pub command: Option<ServeCommand>,
}

#[derive(Debug, Subcommand)]
pub enum ServeCommand {
    /// Create a play session (auto-starts daemon if needed).
    Open(OpenArgs),

    /// Start the daemon in the background.
    Start,

    /// Show daemon status.
    Status,

    /// Stop the running daemon.
    Stop,
}

#[derive(Debug, Parser, Clone)]
pub struct OpenArgs {
    /// DVD / product code (e.g. EBOD-391).
    pub code: String,

    /// Provider pin (default: missav).
    #[arg(long, default_value = "missav")]
    pub provider: Option<String>,

    /// Prefer variants with height ≤ this (session override).
    #[arg(long)]
    pub max_height: Option<u32>,

    /// Optional session TTL in hours (default: no expiry).
    #[arg(long = "ttl")]
    pub ttl_hours: Option<u64>,

    /// Do not auto-start the daemon if it is down.
    #[arg(long)]
    pub no_start: bool,

    /// Print session JSON instead of human text.
    #[arg(long)]
    pub json: bool,

    /// Launch a local video client with the play URL (e.g. vlc, mpv).
    ///
    /// Paths are taken from `[players]` in config (filled by `javinfo login`).
    /// Pass bare `--with` to list available players.
    #[arg(
        long = "with",
        value_name = "PLAYER",
        num_args = 0..=1,
        default_missing_value = ""
    )]
    pub with_player: Option<String>,

    /// Port used when auto-starting the daemon.
    #[arg(short, long, env = "PORT", default_value_t = 8787)]
    pub port: u16,

    /// Bind used when auto-starting the daemon.
    #[arg(long, default_value = "0.0.0.0")]
    pub bind: String,

    /// Default max height when auto-starting the daemon.
    #[arg(long, env = "MAX_HEIGHT", default_value_t = 1080)]
    pub daemon_max_height: u32,
}
