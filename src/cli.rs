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

    /// LAN HLS re-stream proxy for missav/surrit.
    ///
    /// Open `http://<lan-ip>:<port>/<code>/index.m3u8` in VLC / mpv.
    Serve(ServeArgs),
}

#[derive(Debug, Parser)]
pub struct LoginArgs {
    /// API key (`jvi_…`). If omitted, prompt (or use `JAVINFO_API_KEY`).
    #[arg(long = "api-key", env = "JAVINFO_API_KEY")]
    pub api_key: Option<String>,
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
    /// TCP port to listen on.
    #[arg(short, long, env = "PORT", default_value_t = 8787)]
    pub port: u16,

    /// Prefer HLS variants with height ≤ this value.
    #[arg(long, env = "MAX_HEIGHT", default_value_t = 480)]
    pub max_height: u32,

    /// Bind address (default: all interfaces).
    #[arg(long, default_value = "0.0.0.0")]
    pub bind: String,
}
