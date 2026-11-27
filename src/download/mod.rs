//! Production-grade HLS stream downloader (`mp4` / `mkv`), supporting built-in
//! concurrent downloads with progress bar + resume, optional `aria2c` external
//! downloader, proxy routing, cover artwork, and Kodi/Jellyfin `.nfo` generation.

pub mod aria2c;
pub mod builtin;
pub mod http;
pub mod mux;
pub mod resolve;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use color_eyre::eyre::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::api::JavinfoClient;
use crate::cli::{DownloadFormat, DownloaderKind};
use crate::nfo::art::write_atomic;
use crate::nfo::write as nfo_write;
use crate::util::http::build_client_with_proxy;

use self::aria2c::Aria2cOptions;
use self::builtin::format_bytes;
use self::http::{fetch_cover, SegmentFetcher};

const STREAM_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone)]
pub struct DownloadOptions {
    pub code: String,
    pub format: DownloadFormat,
    pub output_dir: PathBuf,
    pub no_folder: bool,
    pub max_height: u32,
    pub provider: Option<String>,
    pub downloader: DownloaderKind,
    pub concurrency: usize,
    pub proxy: Option<String>,
    pub aria2c_path: Option<PathBuf>,
    pub config_aria2c_path: Option<String>,
    pub aria2c_connections: Option<u8>,
    pub aria2c_split: Option<u8>,
    pub aria2c_min_split_size: Option<String>,
    pub aria2c_limit: Option<String>,
    pub aria2c_extra_args: Vec<String>,
    pub no_cover: bool,
    pub no_nfo: bool,
    pub force: bool,
    pub keep_segments: bool,
    pub json: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct DownloadSummary {
    pub code: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub provider: String,
    pub format: DownloadFormat,
    pub downloader: DownloaderKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    pub segments: usize,
    pub resumed_segments: usize,
    pub duration_secs: f64,
    pub video_path: String,
    pub video_bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cover_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nfo_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadLayout {
    pub dir: PathBuf,
    pub video: PathBuf,
    pub cover: PathBuf,
    pub nfo: PathBuf,
    pub part_dir: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct PartManifest {
    variant_url: String,
    segments: usize,
}

pub fn plan_layout(
    output_dir: &Path,
    code: &str,
    format: DownloadFormat,
    no_folder: bool,
) -> DownloadLayout {
    let safe = sanitize_code(code);
    let dir = if no_folder {
        output_dir.to_path_buf()
    } else {
        output_dir.join(&safe)
    };
    let video = dir.join(format!("{safe}.{}", format.ext()));
    let cover = if no_folder {
        dir.join(format!("{safe}-poster.jpg"))
    } else {
        dir.join("poster.jpg")
    };
    let nfo = dir.join(format!("{safe}.nfo"));
    let part_dir = dir.join(format!(".{safe}.part"));
    DownloadLayout {
        dir,
        video,
        cover,
        nfo,
        part_dir,
    }
}

pub fn sanitize_code(code: &str) -> String {
    let cleaned: String = code
        .trim()
        .chars()
        .map(|c| match c {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '-' | '_' | '.' => c,
            _ => '_',
        })
        .collect();
    let trimmed = cleaned.trim_matches(|c| c == '.' || c == '_');
    if trimmed.is_empty() {
        "video".to_string()
    } else {
        trimmed.to_uppercase()
    }
}

pub fn format_duration(secs: f64) -> String {
    let total = secs.round().max(0.0) as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h:02}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

pub async fn run(opts: &DownloadOptions) -> Result<DownloadSummary> {
    let raw_code = opts.code.trim();
    if raw_code.is_empty() {
        bail!("no DVD code given — example: `javinfo download EBOD-391`");
    }

    // Fail fast before network I/O if required external tools or proxy URL are invalid.
    let ffmpeg = mux::resolve_ffmpeg_path()?;
    let aria2c_exe = match opts.downloader {
        DownloaderKind::Aria2c => Some(aria2c::resolve_aria2c_path(
            opts.aria2c_path.as_deref(),
            opts.config_aria2c_path.as_deref(),
        )?),
        DownloaderKind::Builtin => None,
    };

    let proxy = opts.proxy.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let api = JavinfoClient::from_config_with_proxy(proxy)?;
    let http_client = build_client_with_proxy(proxy, STREAM_TIMEOUT)?;

    // 1. Resolve title + HLS master URL from javinfo API.
    let (provider, movie, streams) =
        resolve::resolve_movie_stream(&api, raw_code, opts.provider.as_deref()).await?;

    let canonical_code = movie
        .result
        .as_ref()
        .and_then(|r| r.dvd_id.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(raw_code)
        .to_string();

    let title = movie.result.as_ref().and_then(|r| {
        r.title_en
            .as_deref()
            .or(r.title_ja.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    });

    let layout = plan_layout(&opts.output_dir, &canonical_code, opts.format, opts.no_folder);
    if layout.video.exists() && !opts.force {
        bail!(
            "output already exists: {} — pass `--force` to overwrite",
            layout.video.display()
        );
    }

    // 2. Resolve master + variant playlist into ordered segment specs.
    let hls = resolve::resolve_hls(&http_client, &streams.master, opts.max_height).await?;

    // 3. Prepare `.part/` directory and check manifest for safe resume.
    prepare_part_dir(&layout.part_dir, &hls.variant_url, hls.segments.len()).await?;

    if !opts.json {
        match &title {
            Some(t) => println!("{canonical_code}  {t}"),
            None => println!("{canonical_code}"),
        }
        let res = hls
            .height
            .map(|h| format!("{h}p"))
            .unwrap_or_else(|| "auto".into());
        println!(
            "stream  {provider} · {res} · {} segments · {}",
            hls.segments.len(),
            format_duration(hls.duration_secs)
        );
        println!("dest    {}", layout.video.display());
        match opts.downloader {
            DownloaderKind::Builtin => {
                println!(
                    "using   builtin ({} workers)",
                    opts.concurrency.clamp(1, 64)
                );
            }
            DownloaderKind::Aria2c => {
                println!(
                    "using   aria2c ({} concurrent, {})",
                    opts.concurrency.clamp(1, 64),
                    aria2c_exe
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(|| "aria2c".into())
                );
            }
        }
        if let Some(p) = proxy {
            println!("proxy   {p}");
        }
    }

    // 4. Download all segments via builtin or aria2c.
    let fetcher = Arc::new(SegmentFetcher::new(http_client.clone()));
    let segment_count = hls.segments.len();
    let resumed_segments = match opts.downloader {
        DownloaderKind::Builtin => {
            let stats = builtin::download_segments(
                Arc::clone(&fetcher),
                &hls.segments,
                &layout.part_dir,
                opts.concurrency,
                !opts.json,
            )
            .await?;
            stats.resumed
        }
        DownloaderKind::Aria2c => {
            let aria_opts = Aria2cOptions {
                exe: aria2c_exe.expect("aria2c path resolved upfront"),
                concurrency: opts.concurrency,
                connections: opts.aria2c_connections,
                split: opts.aria2c_split,
                min_split_size: opts.aria2c_min_split_size.clone(),
                limit: opts.aria2c_limit.clone(),
                extra_args: opts.aria2c_extra_args.clone(),
                quiet: opts.json,
            };
            let stats =
                aria2c::download_segments(Arc::clone(&fetcher), hls.segments, &layout.part_dir, &aria_opts)
                    .await?;
            stats.resumed
        }
    };

    // 5. Remux segments into target container (.mp4 / .mkv).
    if !opts.json {
        println!("remux   ffmpeg -> {}", opts.format.ext());
    }
    let video_bytes = mux::remux(&ffmpeg, &layout.part_dir, segment_count, &layout.video, opts.format).await?;

    if !opts.keep_segments
        && let Err(e) = tokio::fs::remove_dir_all(&layout.part_dir).await
    {
        warn!(
            dir = %layout.part_dir.display(),
            "could not remove temporary segment directory: {e}"
        );
    }

    // 6. Download cover image (non-fatal if upstream artwork fails).
    let cover_path = if !opts.no_cover {
        let cover_url = movie.result.as_ref().and_then(|r| {
            r.jacket_full_url
                .as_deref()
                .or(r.jacket_thumb_url.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty())
        });
        if let Some(url) = cover_url {
            match fetch_cover(&http_client, url).await {
                Ok(bytes) => match write_atomic(&layout.cover, &bytes).await {
                    Ok(()) => Some(layout.cover.display().to_string()),
                    Err(e) => {
                        warn!("could not write cover image {}: {e}", layout.cover.display());
                        None
                    }
                },
                Err(e) => {
                    warn!("could not download cover image ({url}): {e}");
                    None
                }
            }
        } else {
            None
        }
    } else {
        None
    };

    // 7. Write Kodi/Jellyfin `.nfo` file (non-fatal warning on failure).
    let nfo_path = if !opts.no_nfo {
        let xml = nfo_write::render(
            &movie,
            &nfo_write::now_rfc3339(),
            env!("CARGO_PKG_VERSION"),
            None,
        );
        match write_atomic(&layout.nfo, xml.as_bytes()).await {
            Ok(()) => Some(layout.nfo.display().to_string()),
            Err(e) => {
                warn!("could not write NFO {}: {e}", layout.nfo.display());
                None
            }
        }
    } else {
        None
    };

    if !opts.json {
        println!(
            "video   {} ({})",
            layout.video.display(),
            format_bytes(video_bytes)
        );
        if let Some(ref c) = cover_path {
            println!("cover   {c}");
        }
        if let Some(ref n) = nfo_path {
            println!("nfo     {n}");
        }
    }

    Ok(DownloadSummary {
        code: canonical_code,
        title,
        provider,
        format: opts.format,
        downloader: opts.downloader,
        height: hls.height,
        segments: segment_count,
        resumed_segments,
        duration_secs: hls.duration_secs,
        video_path: layout.video.display().to_string(),
        video_bytes,
        cover_path,
        nfo_path,
    })
}

async fn prepare_part_dir(part_dir: &Path, variant_url: &str, segments: usize) -> Result<()> {
    let manifest_path = part_dir.join("manifest.json");
    let expected = PartManifest {
        variant_url: variant_url.to_string(),
        segments,
    };

    let matches_existing = tokio::fs::read_to_string(&manifest_path)
        .await
        .ok()
        .and_then(|raw| serde_json::from_str::<PartManifest>(&raw).ok())
        .is_some_and(|existing| existing == expected);

    if !matches_existing && part_dir.exists() {
        tokio::fs::remove_dir_all(part_dir)
            .await
            .wrap_err_with(|| format!("could not clean stale part dir {}", part_dir.display()))?;
    }

    tokio::fs::create_dir_all(part_dir)
        .await
        .wrap_err_with(|| format!("could not create part dir {}", part_dir.display()))?;

    if !matches_existing {
        let json = serde_json::to_string_pretty(&expected)?;
        tokio::fs::write(&manifest_path, json)
            .await
            .wrap_err_with(|| format!("could not write {}", manifest_path.display()))?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plans_folder_and_flat_layouts() {
        let base = PathBuf::from("/home/u/Downloads");

        let foldered = plan_layout(&base, "ebod-391", DownloadFormat::Mp4, false);
        assert_eq!(foldered.dir, base.join("EBOD-391"));
        assert_eq!(foldered.video, base.join("EBOD-391/EBOD-391.mp4"));
        assert_eq!(foldered.cover, base.join("EBOD-391/poster.jpg"));
        assert_eq!(foldered.nfo, base.join("EBOD-391/EBOD-391.nfo"));
        assert_eq!(foldered.part_dir, base.join("EBOD-391/.EBOD-391.part"));

        let flat = plan_layout(&base, "EBOD-391", DownloadFormat::Mkv, true);
        assert_eq!(flat.dir, base);
        assert_eq!(flat.video, base.join("EBOD-391.mkv"));
        assert_eq!(flat.cover, base.join("EBOD-391-poster.jpg"));
        assert_eq!(flat.nfo, base.join("EBOD-391.nfo"));
    }

    #[test]
    fn sanitizes_codes_for_filesystem() {
        assert_eq!(sanitize_code(" ebod-391 "), "EBOD-391");
        assert_eq!(sanitize_code("foo/bar:baz"), "FOO_BAR_BAZ");
        assert_eq!(sanitize_code("..."), "video");
    }

    #[test]
    fn formats_durations() {
        assert_eq!(format_duration(65.0), "01:05");
        assert_eq!(format_duration(3661.0), "01:01:01");
    }

    async fn generate_test_ts_segment(dir: &Path, ffmpeg: &Path) -> Vec<u8> {
        let seg_path = dir.join("sample.ts");
        let status = tokio::process::Command::new(ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "color=c=black:s=64x64:d=0.5:r=10",
                "-f",
                "lavfi",
                "-i",
                "anullsrc=r=44100:cl=stereo:d=0.5",
                "-c:v",
                "mpeg2video",
                "-c:a",
                "aac",
                "-shortest",
                "-f",
                "mpegts",
            ])
            .arg(&seg_path)
            .status()
            .await
            .unwrap();
        assert!(status.success(), "ffmpeg failed generating test segment");
        tokio::fs::read(&seg_path).await.unwrap()
    }

    #[tokio::test]
    async fn e2e_builtin_and_aria2c_download_resume_and_remux() {
        let Some(ffmpeg) = crate::players::find_on_path("ffmpeg") else {
            return;
        };

        let tmp = std::env::temp_dir().join(format!(
            "javinfo-dl-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        tokio::fs::create_dir_all(&tmp).await.unwrap();

        let ts_bytes = generate_test_ts_segment(&tmp, &ffmpeg).await;
        // Second segment wrapped with a fake PNG prefix to verify stripping across both backends.
        let mut png_wrapped = vec![0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
        png_wrapped.resize(256, 0x00);
        png_wrapped.extend_from_slice(&ts_bytes);

        let ts0 = ts_bytes.clone();
        let ts1 = png_wrapped.clone();
        let app = axum::Router::new()
            .route(
                "/seg0.jpeg",
                axum::routing::get(move || {
                    let b = ts0.clone();
                    async move { b }
                }),
            )
            .route(
                "/seg1.png",
                axum::routing::get(move || {
                    let b = ts1.clone();
                    async move { b }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let base = format!("http://{addr}");

        let specs = vec![
            resolve::SegmentSpec {
                index: 0,
                primary_url: format!("{base}/seg0.jpeg"),
                alt_urls: vec![],
            },
            resolve::SegmentSpec {
                index: 1,
                primary_url: format!("{base}/seg1.png"),
                alt_urls: vec![],
            },
        ];

        let fetcher = Arc::new(SegmentFetcher::new(reqwest::Client::new()));

        // 1. Built-in download + resume + remux to MP4 & MKV.
        let part_builtin = tmp.join("part-builtin");
        prepare_part_dir(&part_builtin, &format!("{base}/video.m3u8"), specs.len())
            .await
            .unwrap();
        let s1 = builtin::download_segments(Arc::clone(&fetcher), &specs, &part_builtin, 2, false)
            .await
            .unwrap();
        assert_eq!(s1.resumed, 0);

        // Second run must resume all segments without re-fetching.
        let s2 = builtin::download_segments(Arc::clone(&fetcher), &specs, &part_builtin, 2, false)
            .await
            .unwrap();
        assert_eq!(s2.resumed, 2);

        let mp4_out = tmp.join("out.mp4");
        let mp4_len = mux::remux(&ffmpeg, &part_builtin, specs.len(), &mp4_out, DownloadFormat::Mp4)
            .await
            .unwrap();
        assert!(mp4_len > 1000);

        let mkv_out = tmp.join("out.mkv");
        let mkv_len = mux::remux(&ffmpeg, &part_builtin, specs.len(), &mkv_out, DownloadFormat::Mkv)
            .await
            .unwrap();
        assert!(mkv_len > 1000);

        // 2. aria2c download through ephemeral loopback relay + PNG strip + resume + remux.
        if let Some(aria2c_exe) = crate::players::find_on_path("aria2c") {
            let part_aria = tmp.join("part-aria");
            prepare_part_dir(&part_aria, &format!("{base}/video.m3u8"), specs.len())
                .await
                .unwrap();
            let opts = Aria2cOptions {
                exe: aria2c_exe,
                concurrency: 2,
                connections: Some(2),
                split: None,
                min_split_size: None,
                limit: None,
                extra_args: vec![],
                quiet: true,
            };
            let a1 = aria2c::download_segments(Arc::clone(&fetcher), specs.clone(), &part_aria, &opts)
                .await
                .unwrap();
            assert_eq!(a1.resumed, 0);

            let a2 = aria2c::download_segments(Arc::clone(&fetcher), specs.clone(), &part_aria, &opts)
                .await
                .unwrap();
            assert_eq!(a2.resumed, 2);

            let aria_mp4 = tmp.join("aria.mp4");
            let aria_len =
                mux::remux(&ffmpeg, &part_aria, specs.len(), &aria_mp4, DownloadFormat::Mp4)
                    .await
                    .unwrap();
            assert!(aria_len > 1000);
        }

        let _ = tokio::fs::remove_dir_all(&tmp).await;
    }
}
