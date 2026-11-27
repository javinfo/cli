use color_eyre::eyre::{bail, Result};

use crate::cli::{DownloadArgs, DownloadFormat, DownloaderKind, SegmentFallbackMode};
use crate::config::{expand_tilde, Config};
use crate::download::{self, DownloadOptions};

const DEFAULT_MAX_HEIGHT: u32 = 1080;
const DEFAULT_CONCURRENCY: usize = 8;

pub async fn run(args: DownloadArgs) -> Result<()> {
    let cfg = Config::load().unwrap_or_default();
    let opts = build_options(args, &cfg)?;
    let summary = download::run(&opts).await?;
    if opts.json {
        println!("{}", serde_json::to_string_pretty(&summary)?);
    }
    Ok(())
}

fn build_options(args: DownloadArgs, cfg: &Config) -> Result<DownloadOptions> {
    let dl = &cfg.download;

    let format = match args.format {
        Some(f) => f,
        None => parse_config_format(dl.format.as_deref())?,
    };

    let has_aria2c_flags = args.aria2c_path.is_some()
        || args.aria2c_connections.is_some()
        || args.aria2c_split.is_some()
        || args.aria2c_min_split_size.is_some()
        || args.aria2c_limit.is_some()
        || !args.aria2c_args.is_empty();

    let downloader = if args.use_aria2c {
        DownloaderKind::Aria2c
    } else if let Some(explicit) = args.downloader {
        if explicit == DownloaderKind::Builtin && has_aria2c_flags {
            bail!(
                "`--aria2c-*` flags cannot be combined with `--downloader builtin` — use `--aria2c` or `--downloader aria2c`"
            );
        }
        explicit
    } else if has_aria2c_flags {
        DownloaderKind::Aria2c
    } else {
        parse_config_downloader(dl.downloader.as_deref())?
    };

    let output_dir = match args.output {
        Some(p) => expand_tilde(&p.to_string_lossy()),
        None => cfg.download_dir(),
    };

    let max_height = args
        .max_height
        .or(dl.max_height)
        .unwrap_or(DEFAULT_MAX_HEIGHT);

    let concurrency = args
        .concurrency
        .or(dl.concurrency)
        .unwrap_or(DEFAULT_CONCURRENCY);

    let proxy = args
        .proxy
        .as_deref()
        .or(dl.proxy.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let segment_fallback = match args.segment_fallback {
        Some(mode) => mode,
        None => parse_config_segment_fallback(dl.segment_fallback.as_deref())?,
    };

    // Config `aria2c_args` first, CLI `--aria2c-arg` second so CLI overrides config.
    let mut aria2c_extra_args = dl.aria2c_args.clone();
    aria2c_extra_args.extend(args.aria2c_args);

    Ok(DownloadOptions {
        code: args.code,
        format,
        output_dir,
        no_folder: args.no_folder,
        max_height,
        provider: args.provider,
        downloader,
        concurrency,
        proxy,
        segment_fallback,
        aria2c_path: args.aria2c_path,
        config_aria2c_path: dl.aria2c_path.clone(),
        aria2c_connections: args.aria2c_connections,
        aria2c_split: args.aria2c_split,
        aria2c_min_split_size: args.aria2c_min_split_size,
        aria2c_limit: args.aria2c_limit,
        aria2c_extra_args,
        no_cover: args.no_cover,
        no_nfo: args.no_nfo,
        force: args.force,
        keep_segments: args.keep_segments,
        json: args.json,
    })
}

fn parse_config_format(raw: Option<&str>) -> Result<DownloadFormat> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(DownloadFormat::Mp4),
        Some(v) if v.eq_ignore_ascii_case("mp4") => Ok(DownloadFormat::Mp4),
        Some(v) if v.eq_ignore_ascii_case("mkv") => Ok(DownloadFormat::Mkv),
        Some(other) => {
            bail!(
                "invalid `download.format` in config.toml: `{other}` (expected `mp4` or `mkv`)"
            );
        }
    }
}

fn parse_config_downloader(raw: Option<&str>) -> Result<DownloaderKind> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(DownloaderKind::Builtin),
        Some(v) if v.eq_ignore_ascii_case("builtin") => Ok(DownloaderKind::Builtin),
        Some(v) if v.eq_ignore_ascii_case("aria2c") => Ok(DownloaderKind::Aria2c),
        Some(other) => {
            bail!(
                "invalid `download.downloader` in config.toml: `{other}` (expected `builtin` or `aria2c`)"
            );
        }
    }
}

fn parse_config_segment_fallback(raw: Option<&str>) -> Result<SegmentFallbackMode> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(SegmentFallbackMode::AnyVariant),
        Some(v) if v.eq_ignore_ascii_case("any-variant") => Ok(SegmentFallbackMode::AnyVariant),
        Some(v) if v.eq_ignore_ascii_case("same-variant") => Ok(SegmentFallbackMode::SameVariant),
        Some(v) if v.eq_ignore_ascii_case("none") => Ok(SegmentFallbackMode::None),
        Some(other) => {
            bail!(
                "invalid `download.segment_fallback` in config.toml: `{other}` (expected `any-variant`, `same-variant`, or `none`)"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::Cli;
    use clap::Parser;

    fn parse_dl(argv: &[&str]) -> DownloadArgs {
        let cli = Cli::try_parse_from(argv).unwrap();
        match cli.command {
            crate::cli::Commands::Download(a) => a,
            other => panic!("expected download, got {other:?}"),
        }
    }

    #[test]
    fn cli_overrides_config_defaults() {
        let cfg: Config = toml::from_str(
            r#"
[download]
dir = "/media/jav"
format = "mkv"
max_height = 720
concurrency = 6
downloader = "aria2c"
proxy = "http://127.0.0.1:7890"
segment_fallback = "same-variant"
aria2c_args = ["-x", "4"]
"#,
        )
        .unwrap();

        let args = parse_dl(&["javinfo", "dl", "EBOD-391"]);
        let opts = build_options(args, &cfg).unwrap();
        assert_eq!(opts.format, DownloadFormat::Mkv);
        assert_eq!(opts.downloader, DownloaderKind::Aria2c);
        assert_eq!(opts.max_height, 720);
        assert_eq!(opts.concurrency, 6);
        assert_eq!(opts.output_dir.to_string_lossy(), "/media/jav");
        assert_eq!(opts.proxy.as_deref(), Some("http://127.0.0.1:7890"));
        assert_eq!(opts.segment_fallback, SegmentFallbackMode::SameVariant);
        assert_eq!(opts.aria2c_extra_args, vec!["-x", "4"]);

        let override_args = parse_dl(&[
            "javinfo",
            "download",
            "EBOD-391",
            "-f",
            "mp4",
            "-d",
            "builtin",
            "-j",
            "12",
            "--proxy",
            "socks5h://127.0.0.1:1080",
            "--segment-fallback",
            "none",
        ]);
        let opts2 = build_options(override_args, &cfg).unwrap();
        assert_eq!(opts2.format, DownloadFormat::Mp4);
        assert_eq!(opts2.downloader, DownloaderKind::Builtin);
        assert_eq!(opts2.concurrency, 12);
        assert_eq!(opts2.proxy.as_deref(), Some("socks5h://127.0.0.1:1080"));
        assert_eq!(opts2.segment_fallback, SegmentFallbackMode::None);
    }

    #[test]
    fn aria2c_flags_auto_select_aria2c_and_conflict_with_explicit_builtin() {
        let cfg = Config::default();

        let args = parse_dl(&["javinfo", "dl", "EBOD-391", "--aria2c-limit", "5M"]);
        let opts = build_options(args, &cfg).unwrap();
        assert_eq!(opts.downloader, DownloaderKind::Aria2c);
        assert_eq!(opts.aria2c_limit.as_deref(), Some("5M"));

        let bad = parse_dl(&[
            "javinfo",
            "dl",
            "EBOD-391",
            "--downloader",
            "builtin",
            "--aria2c-limit",
            "5M",
        ]);
        assert!(build_options(bad, &cfg).is_err());
    }
}
