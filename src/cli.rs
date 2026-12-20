use std::path::PathBuf;

use clap::{Parser, Subcommand, ValueEnum};
use serde::{Deserialize, Serialize};

use crate::commands::{
    analytics::AnalyticsArgs,
    discover::DiscoverArgs,
    idols::{IdolArgs, IdolsArgs},
    query::QueryArgs,
    random::RandomArgs,
    resolve::ResolveArgs,
    stats::StatsArgs,
    vision::VisionArgs,
};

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

    /// Download an HLS stream to MP4 (default) or MKV, with cover image and NFO.
    ///
    /// Saves into `<download_dir>/<CODE>/` (default `~/Downloads/<CODE>/`,
    /// configurable via `[download]` in config.toml). Supports built-in parallel
    /// downloader (with progress bar + resume) or optional `aria2c`, plus proxy.
    #[command(visible_alias = "dl")]
    Download(DownloadArgs),

    /// Show auth (key + account profile), configured players, and serve daemon status.
    Status(StatusArgs),

    /// Scan local videos, pull metadata, write NFO + artwork.
    ///
    /// Default: sidecars next to each file (no rename). `--write` folders
    /// and renames; `--write torrent` also drops torrent/magnet files and
    /// pins provider `javdb`.
    Nfo(NfoArgs),

    /// Search titles or browse by filter via `POST /query`.
    ///
    /// Supports free-text search, metadata filters, sorting, and pagination.
    #[command(visible_alias = "search")]
    Query(QueryArgs),

    /// Fetch random full movie records via `GET /random`.
    Random(RandomArgs),

    /// Search or filter performers via `POST /idols`.
    Idols(IdolsArgs),

    /// Look up a performer bio by ID via `GET /idols/{id}`.
    Idol(IdolArgs),

    /// Discovery endpoints under `/discover/*`.
    ///
    /// Trending, underrated, autocomplete, similar titles, duel, calendar,
    /// tags, studios, series, genres, random picks, for-you, and stats.
    Discover(DiscoverArgs),

    /// Code resolution, share cards, batch lookups, compare, provenance, and streams.
    Resolve(ResolveArgs),

    /// Performer analytics, leaderboards, and market trends under `/analytics/*`.
    Analytics(AnalyticsArgs),

    /// Reverse image/clip identification, frame fetch, and feedback under `/vision/*`.
    Vision(VisionArgs),

    /// Show unauthenticated index counts (`GET /stats`) or health (`GET /status.json`).
    Stats(StatsArgs),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DownloadFormat {
    Mp4,
    Mkv,
}

impl DownloadFormat {
    pub fn ext(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::Mkv => "mkv",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DownloaderKind {
    Builtin,
    Aria2c,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, ValueEnum, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SegmentFallbackMode {
    /// Retry primary, then substitute from other variants / mirror hosts.
    #[default]
    AnyVariant,
    /// Retry primary, then allow same-resolution fallback on a sibling host only.
    SameVariant,
    /// Retry primary only; do not substitute from other variants or mirror hosts.
    None,
}

#[derive(Debug, Parser)]
pub struct DownloadArgs {
    /// DVD / product code (e.g. EBOD-391, SSIS-001).
    pub code: String,

    /// Output container format (`mp4` or `mkv`). Default: `mp4` (or `download.format` in config).
    #[arg(short = 'f', long = "format", value_enum)]
    pub format: Option<DownloadFormat>,

    /// Base output directory. Default: `download.dir` in config, else `~/Downloads`.
    ///
    /// Saves into `<DIR>/<CODE>/` unless `--no-folder` is passed.
    #[arg(short = 'o', long = "output", value_name = "DIR", env = "JAVINFO_DOWNLOAD_DIR")]
    pub output: Option<PathBuf>,

    /// Write files directly into the output directory instead of a `<CODE>/` subfolder.
    #[arg(long)]
    pub no_folder: bool,

    /// Prefer HLS variants with height <= this value (default: 1080 or config).
    #[arg(long, env = "MAX_HEIGHT")]
    pub max_height: Option<u32>,

    /// Ask one stream provider only (`missav` or `sextb`) instead of trying each.
    #[arg(long, value_name = "NAME")]
    pub provider: Option<String>,

    /// Downloader backend (`builtin` or `aria2c`). Default: `builtin` (or config).
    #[arg(short = 'd', long = "downloader", value_enum)]
    pub downloader: Option<DownloaderKind>,

    /// Shorthand for `--downloader aria2c`.
    #[arg(long = "aria2c", conflicts_with = "downloader")]
    pub use_aria2c: bool,

    /// Concurrent segment downloads (built-in: default 8; aria2c: `-j`).
    #[arg(short = 'j', long = "concurrency", value_name = "N")]
    pub concurrency: Option<usize>,

    /// Upstream HTTP/HTTPS/SOCKS5 proxy URL (e.g. `http://127.0.0.1:7890`, `socks5h://127.0.0.1:1080`).
    #[arg(long = "proxy", value_name = "URL")]
    pub proxy: Option<String>,

    /// Segment fallback policy when a segment fails after retries (`any-variant`, `same-variant`, `none`).
    #[arg(long = "segment-fallback", value_enum)]
    pub segment_fallback: Option<SegmentFallbackMode>,

    /// Path to `aria2c` executable (overrides PATH and `download.aria2c_path`).
    #[arg(long = "aria2c-path", value_name = "PATH")]
    pub aria2c_path: Option<PathBuf>,

    /// Connections per server for aria2c (`-x`, 1–16).
    #[arg(long = "aria2c-connections", value_name = "N")]
    pub aria2c_connections: Option<u8>,

    /// Splits per segment for aria2c (`-s`).
    #[arg(long = "aria2c-split", value_name = "N")]
    pub aria2c_split: Option<u8>,

    /// Minimum split size for aria2c (`--min-split-size`, e.g. `1M`).
    #[arg(long = "aria2c-min-split-size", value_name = "SIZE")]
    pub aria2c_min_split_size: Option<String>,

    /// Overall download speed limit for aria2c (`--max-overall-download-limit`, e.g. `5M`, `500K`).
    #[arg(long = "aria2c-limit", value_name = "RATE")]
    pub aria2c_limit: Option<String>,

    /// Extra argument passed verbatim to `aria2c` (repeatable, e.g. `--aria2c-arg=--retry-wait=3`).
    #[arg(long = "aria2c-arg", value_name = "ARG", allow_hyphen_values = true)]
    pub aria2c_args: Vec<String>,

    /// Skip downloading the cover image (`poster.jpg`).
    #[arg(long)]
    pub no_cover: bool,

    /// Skip writing the Kodi/Jellyfin `.nfo` file.
    #[arg(long)]
    pub no_nfo: bool,

    /// Overwrite existing output video file if present.
    #[arg(long)]
    pub force: bool,

    /// Keep intermediate `.part/` segment directory after remux.
    #[arg(long)]
    pub keep_segments: bool,

    /// Print JSON summary instead of human text (suppresses progress bar).
    #[arg(long)]
    pub json: bool,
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
    /// Other valid options include `javdb`, `javbus`, `dti`, `javarch`, `missav`,
    /// `sextb`, `javdatabase`, and `javlibrary`. Ignored when `--write torrent`
    /// (forced to `javdb`).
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
    /// Omitted = API default waterfall (fanza → dmm → javdatabase → sextb → javlibrary → javbus → javdb → missav → dti → javarch).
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_new_top_level_commands_and_aliases() {
        let cases: &[&[&str]] = &[
            &["javinfo", "query", "SSIS"],
            &["javinfo", "search", "SSIS", "--sort", "rating", "--availability", "playable"],
            &["javinfo", "random", "--num", "5"],
            &["javinfo", "idols", "yua"],
            &["javinfo", "idol", "jd-123"],
            &["javinfo", "discover", "stats"],
            &["javinfo", "resolve", "card", "SSIS-001"],
            &["javinfo", "analytics", "leaderboard"],
            &["javinfo", "vision", "clip", "sample.mp4"],
            &["javinfo", "stats"],
            &["javinfo", "stats", "--health"],
            &["javinfo", "dl", "EBOD-391"],
        ];
        for argv in cases {
            assert!(Cli::try_parse_from(*argv).is_ok(), "failed to parse {argv:?}");
        }

        let search = Cli::try_parse_from(["javinfo", "search", "SSIS"]).unwrap();
        assert!(matches!(search.command, Commands::Query(_)));

        let dl = Cli::try_parse_from(["javinfo", "dl", "EBOD-391"]).unwrap();
        assert!(matches!(dl.command, Commands::Download(_)));
    }

    #[test]
    fn parses_discover_all_subcommands_and_alias() {
        let cases: &[&[&str]] = &[
            &["javinfo", "discover", "trending"],
            &["javinfo", "discover", "underrated"],
            &["javinfo", "discover", "suggest", "ssis"],
            &["javinfo", "discover", "suggestion", "ssis"],
            &["javinfo", "discover", "similar", "SSIS-001"],
            &["javinfo", "discover", "duel"],
            &["javinfo", "discover", "calendar"],
            &["javinfo", "discover", "tags"],
            &["javinfo", "discover", "studios"],
            &["javinfo", "discover", "studios", "S1"],
            &["javinfo", "discover", "series", "MySeries"],
            &["javinfo", "discover", "genres"],
            &["javinfo", "discover", "random"],
            &["javinfo", "discover", "for-you"],
            &["javinfo", "discover", "stats"],
        ];
        for argv in cases {
            let cli = Cli::try_parse_from(*argv)
                .unwrap_or_else(|e| panic!("failed to parse {argv:?}: {e}"));
            assert!(matches!(cli.command, Commands::Discover(_)));
        }
    }

    #[test]
    fn parses_resolve_all_subcommands_and_alias() {
        let cases: &[&[&str]] = &[
            &["javinfo", "resolve", "card", "SSIS-001"],
            &["javinfo", "resolve", "lookup", "SSIS-001", "-f", "svg"],
            &["javinfo", "resolve", "batch", "SSIS-001", "EBOD-391"],
            &["javinfo", "resolve", "compare", "SSIS-001", "EBOD-391"],
            &["javinfo", "resolve", "provenance", "SSIS-001"],
            &["javinfo", "resolve", "streams", "SSIS-001"],
        ];
        for argv in cases {
            let cli = Cli::try_parse_from(*argv)
                .unwrap_or_else(|e| panic!("failed to parse {argv:?}: {e}"));
            assert!(matches!(cli.command, Commands::Resolve(_)));
        }
    }

    #[test]
    fn parses_analytics_all_subcommands() {
        let cases: &[&[&str]] = &[
            &["javinfo", "analytics", "idol", "stats", "Yua"],
            &["javinfo", "analytics", "idol", "ohlc", "Yua", "--bucket", "week"],
            &["javinfo", "analytics", "idol", "costars", "Yua", "--num", "5"],
            &["javinfo", "analytics", "idol", "timeline", "Yua"],
            &["javinfo", "analytics", "leaderboard", "--metric", "momentum"],
            &["javinfo", "analytics", "market", "--weeks", "8", "--movers", "5"],
        ];
        for argv in cases {
            let cli = Cli::try_parse_from(*argv)
                .unwrap_or_else(|e| panic!("failed to parse {argv:?}: {e}"));
            assert!(matches!(cli.command, Commands::Analytics(_)));
        }
    }

    #[test]
    fn parses_vision_all_subcommands() {
        let cases: &[&[&str]] = &[
            &["javinfo", "vision", "image", "shot.jpg", "--save-frames", "frames"],
            &["javinfo", "vision", "clip", "sample.mp4"],
            &["javinfo", "vision", "frame", "/vision/frame/s/e/SSIS-001/0.webp", "out.webp"],
            &["javinfo", "vision", "feedback", "req-1", "correct"],
        ];
        for argv in cases {
            let cli = Cli::try_parse_from(*argv)
                .unwrap_or_else(|e| panic!("failed to parse {argv:?}: {e}"));
            assert!(matches!(cli.command, Commands::Vision(_)));
        }
    }
}
