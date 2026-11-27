use std::path::PathBuf;

use clap::{Parser, Subcommand, ValueEnum};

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
    /// Uses the API provider waterfall by default. Pin with `--providers`.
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

    /// Show auth (key + account profile), configured players, and serve daemon status.
    Status(StatusArgs),

    /// Scan local videos, pull metadata, write NFO + artwork.
    ///
    /// Default: sidecars next to each file (no rename). `--write` folders
    /// and renames; `--write torrent` also drops torrent/magnet files and
    /// pins provider `javdb`.
    Nfo(NfoArgs),
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum NfoWriteArg {
    Default,
    Torrent,
}

#[derive(Debug, Parser)]
pub struct NfoArgs {
    /// Directory or video file to scan.
    pub path: PathBuf,

    /// Print the plan and fetch metadata; write nothing.
    #[arg(long)]
    pub dry_run: bool,

    /// Overwrite existing NFO / artwork.
    #[arg(long)]
    pub force: bool,

    /// Mutate the library: folder + rename (`default`), or that plus torrents.
    ///
    /// Bare `--write` is `--write default`. `--write torrent` includes default.
    #[arg(
        long = "write",
        value_enum,
        num_args = 0..=1,
        default_missing_value = "default"
    )]
    pub write: Option<NfoWriteArg>,

    /// Providers for `/movie` (comma-separated). Default `fanza,dmm`.
    ///
    /// Ignored when `--write torrent` (forced to `javdb`).
    #[arg(long = "provider", value_name = "LIST", default_value = "fanza,dmm")]
    pub provider: String,

    /// Skip poster / fanart / gallery downloads.
    #[arg(long)]
    pub no_images: bool,

    /// Skip trailer / sample download.
    #[arg(long)]
    pub no_trailer: bool,

    /// Max extrafanart stills (after the first gallery image used as fanart).
    #[arg(long, default_value_t = 8)]
    pub max_gallery: usize,

    /// Print JSON summary instead of human text.
    #[arg(long)]
    pub json: bool,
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

    /// Restrict providers (comma-separated), e.g. `missav` or `fanza,missav`.
    ///
    /// Omitted = API default waterfall (fanza → dmm → missav → …).
    #[arg(long = "providers", value_name = "LIST")]
    pub providers: Option<String>,

    /// Print full JSON response instead of human summary.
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

    /// Prefer variants with height ≤ this (session override).
    #[arg(long)]
    pub max_height: Option<u32>,

    /// Optional session TTL in hours (default: no expiry).
    #[arg(long = "ttl")]
    pub ttl_hours: Option<u64>,

    /// Ask one provider only (`missav` or `sextb`) instead of trying each.
    ///
    /// Default order is missav then sextb; missav carries nearly everything, so
    /// pin sextb to exercise it.
    #[arg(long, value_name = "NAME")]
    pub provider: Option<String>,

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
