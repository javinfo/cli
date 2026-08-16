//! Scan → lookup → write pipeline.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use color_eyre::eyre::{bail, Result, WrapErr};
use serde::Serialize;
use tokio::sync::{Mutex, OnceCell};
use tokio::task::JoinSet;

use crate::api::{ApiError, JavinfoClient, MovieResponse};

use super::art::{fetch_all, plan_art, write_atomic};
use super::code::{self, ParsedCode};
use super::http::NfoHttp;
use super::layout::{self, Layout, WriteMode};
use super::provider::ProviderPlan;
use super::scan;
use super::torrent::{self, TorrentKind};
use super::write;

#[derive(Debug, Clone)]
pub struct NfoOptions {
    pub write: WriteMode,
    pub providers: String,
    pub dry_run: bool,
    pub force: bool,
    pub no_images: bool,
    pub no_trailer: bool,
    pub max_gallery: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct NfoItem {
    pub file: String,
    pub code: Option<String>,
    pub status: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct NfoSummary {
    pub scanned: usize,
    pub written: usize,
    pub skipped: usize,
    pub miss: usize,
    pub no_code: usize,
    pub errors: usize,
    pub items: Vec<NfoItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fatal: Option<String>,
}

enum Cached {
    Hit(Box<MovieResponse>),
    Miss,
    Fail(String),
    Fatal(String),
}

type CacheMap = Mutex<HashMap<String, Arc<OnceCell<Cached>>>>;

/// Called once per finished video, as it finishes (completion order).
pub type ItemSink = Box<dyn FnMut(&NfoItem) + Send + Sync>;

pub async fn run(
    path: &Path,
    opt: &NfoOptions,
    mut on_item: Option<ItemSink>,
) -> Result<NfoSummary> {
    if !path.exists() {
        bail!("path not found: {}", path.display());
    }
    let videos = tokio::task::spawn_blocking({
        let path = path.to_path_buf();
        move || scan::find_videos(&path)
    })
    .await
    .wrap_err("scan task failed")?
    .wrap_err("could not scan for videos")?;
    let scan_root = if path.is_file() {
        path.parent().unwrap_or(path).to_path_buf()
    } else {
        path.to_path_buf()
    };

    let http = NfoHttp::new(JavinfoClient::from_config()?)?;
    let cache: Arc<CacheMap> = Arc::new(Mutex::new(HashMap::new()));
    let opt = Arc::new(opt.clone());
    let http = Arc::new(http);
    let scan_root = Arc::new(scan_root);

    let mut set = JoinSet::new();
    for video in videos {
        let http = Arc::clone(&http);
        let cache = Arc::clone(&cache);
        let opt = Arc::clone(&opt);
        let scan_root = Arc::clone(&scan_root);
        set.spawn(async move { process_one(video, scan_root, http, cache, opt).await });
    }

    let scanned = set.len();
    let mut items = Vec::with_capacity(scanned);
    while let Some(joined) = set.join_next().await {
        let item = match joined {
            Ok(item) => item,
            Err(e) => NfoItem {
                file: String::new(),
                code: None,
                status: "error".into(),
                detail: format!("task panicked: {e}"),
            },
        };
        if let Some(sink) = on_item.as_mut() {
            sink(&item);
        }
        items.push(item);
    }
    items.sort_by(|a, b| a.file.cmp(&b.file));

    let mut summary = NfoSummary {
        scanned,
        written: 0,
        skipped: 0,
        miss: 0,
        no_code: 0,
        errors: 0,
        items,
        fatal: None,
    };
    for it in &summary.items {
        match it.status.as_str() {
            "ok" => summary.written += 1,
            "skip" => summary.skipped += 1,
            "miss" => summary.miss += 1,
            "no-code" => summary.no_code += 1,
            _ => summary.errors += 1,
        }
    }
    if http.aborted() {
        summary.fatal = Some("API auth or balance error — remaining lookups stopped".into());
    }
    Ok(summary)
}

async fn process_one(
    video: PathBuf,
    scan_root: Arc<PathBuf>,
    http: Arc<NfoHttp>,
    cache: Arc<CacheMap>,
    opt: Arc<NfoOptions>,
) -> NfoItem {
    let file = video.display().to_string();
    let Some(parsed) = code::parse_from_path(&video) else {
        return item(file, None, "no-code", "no DVD code");
    };
    let code = parsed.code.clone();

    let layout0 = layout::plan(&video, &scan_root, &parsed, &parsed.code, opt.write);
    if !opt.force
        && let Some(existing) = existing_nfo(&video, &layout0)
    {
        return item(
            file,
            Some(code),
            "skip",
            format!("already has nfo ({})", existing.display()),
        );
    }

    let resp = match lookup(&http, &cache, &parsed.code, &opt.providers).await {
        Cached::Hit(r) => r,
        Cached::Miss => return item(file, Some(code), "miss", "nothing found"),
        Cached::Fail(e) => return item(file, Some(code), "error", e),
        Cached::Fatal(e) => return item(file, Some(code), "error", e),
    };

    let dvd = resp
        .result
        .as_ref()
        .and_then(|r| r.dvd_id.as_deref())
        .unwrap_or(parsed.code.as_str())
        .to_string();
    let parsed = ParsedCode {
        code: dvd.clone(),
        part: parsed.part,
    };
    let mut layout = layout::plan(&video, &scan_root, &parsed, &dvd, opt.write);

    if opt.dry_run {
        return item(file, Some(dvd), "ok", dry_detail(&resp, opt.write));
    }

    if let Some(dest) = layout.move_video_to.clone() {
        if dest.exists() && !same_file(&video, &dest) {
            eprintln!(
                "warn: will not overwrite existing video {}",
                dest.display()
            );
            layout = layout::plan(&video, &scan_root, &parsed, &dvd, WriteMode::Off);
        } else if let Err(e) = move_video(&video, &dest).await {
            return item(file, Some(dvd), "error", format!("could not move video: {e}"));
        }
    }

    let result = resp.result.clone().unwrap_or_default();
    let art = plan_art(&result, opt.max_gallery);
    let wrote_art = fetch_all(
        &http,
        &layout,
        &art,
        opt.force,
        opt.no_images,
        opt.no_trailer,
    )
    .await;

    if opt.write.torrents() {
        let extra = result.extra.clone().unwrap_or_default();
        for job in torrent::jobs(&layout, &extra) {
            if job.dest.exists() && !opt.force {
                continue;
            }
            match job.kind {
                TorrentKind::Download(url) => match http.get_bytes(&url).await {
                    Ok(bytes) => {
                        if let Err(e) = write_atomic(&job.dest, &bytes).await {
                            eprintln!("warn: torrent write failed: {e}");
                        }
                    }
                    Err(e) => eprintln!("warn: torrent download failed: {e}"),
                },
                TorrentKind::Magnet(body) => {
                    if let Err(e) = write_atomic(&job.dest, body.as_bytes()).await {
                        eprintln!("warn: magnet write failed: {e}");
                    }
                }
            }
        }
    }

    let local_trailer = if layout.trailer.exists() {
        layout
            .trailer
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::to_string)
    } else {
        None
    };
    let xml = write::render(
        &resp,
        &write::now_rfc3339(),
        env!("CARGO_PKG_VERSION"),
        local_trailer.as_deref(),
    );
    if let Err(e) = write_atomic(&layout.nfo, xml.as_bytes()).await {
        return item(file, Some(dvd), "error", format!("could not write nfo: {e}"));
    }

    let mut bits = wrote_art;
    if bits.is_empty() {
        bits.push("nfo".into());
    }
    item(file, Some(dvd), "ok", bits.join(" "))
}

async fn lookup(
    http: &NfoHttp,
    cache: &CacheMap,
    code: &str,
    providers: &str,
) -> Cached {
    let cell = {
        let mut g = cache.lock().await;
        g.entry(code.to_ascii_uppercase())
            .or_insert_with(|| Arc::new(OnceCell::new()))
            .clone()
    };
    cell.get_or_init(|| async {
        if http.aborted() {
            return Cached::Fatal("stopped".into());
        }
        match http.lookup(code, providers).await {
            Ok(r) => {
                if r.result.is_none() {
                    Cached::Miss
                } else {
                    Cached::Hit(Box::new(r))
                }
            }
            Err(ApiError::NotFound(_)) => Cached::Miss,
            Err(ApiError::Unauthorized) => Cached::Fatal(ApiError::Unauthorized.to_string()),
            Err(ApiError::PaymentRequired) => Cached::Fatal(ApiError::PaymentRequired.to_string()),
            Err(e) => Cached::Fail(e.to_string()),
        }
    })
    .await
    .clone_lookup()
}

trait CloneLookup {
    fn clone_lookup(&self) -> Cached;
}

impl CloneLookup for Cached {
    fn clone_lookup(&self) -> Cached {
        match self {
            Cached::Hit(r) => Cached::Hit(r.clone()),
            Cached::Miss => Cached::Miss,
            Cached::Fail(s) => Cached::Fail(s.clone()),
            Cached::Fatal(s) => Cached::Fatal(s.clone()),
        }
    }
}

fn existing_nfo(video: &Path, layout: &Layout) -> Option<PathBuf> {
    let next = video.with_extension("nfo");
    if next.is_file() {
        return Some(next);
    }
    if layout.nfo.is_file() {
        return Some(layout.nfo.clone());
    }
    None
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(x), Ok(y)) => x == y,
        _ => a == b,
    }
}

async fn move_video(src: &Path, dest: &Path) -> Result<()> {
    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .wrap_err_with(|| format!("could not create {}", parent.display()))?;
    }
    match tokio::fs::rename(src, dest).await {
        Ok(()) => Ok(()),
        Err(e) if e.raw_os_error() == Some(libc::EXDEV) => {
            tokio::fs::copy(src, dest)
                .await
                .wrap_err("copy across filesystems failed")?;
            tokio::fs::remove_file(src)
                .await
                .wrap_err("could not remove original after copy")?;
            Ok(())
        }
        Err(e) => Err(e).wrap_err_with(|| {
            format!("could not move {} → {}", src.display(), dest.display())
        }),
    }
}

fn dry_detail(resp: &MovieResponse, mode: WriteMode) -> String {
    let mut bits = vec!["dry-run".to_string()];
    if let Some(r) = &resp.result {
        if r.jacket_full_url.is_some() {
            bits.push("poster".into());
        }
        if write::trailer_url(r).is_some() {
            bits.push("trailer".into());
        }
    }
    if mode.torrents() {
        bits.push("torrent".into());
    }
    bits.join(" ")
}

fn item(file: String, code: Option<String>, status: &str, detail: impl Into<String>) -> NfoItem {
    NfoItem {
        file,
        code,
        status: status.into(),
        detail: detail.into(),
    }
}

pub fn print_human(summary: &NfoSummary, plan: &ProviderPlan) {
    if let Some(w) = &plan.warning {
        eprintln!("{w}");
    }
    println!("scan   {} videos", summary.scanned);
    print!(
        "done   {} written  {} skipped  {} miss  {} no-code",
        summary.written, summary.skipped, summary.miss, summary.no_code
    );
    if summary.errors > 0 {
        print!("  {} error", summary.errors);
    }
    println!();
    if let Some(f) = &summary.fatal {
        eprintln!("error: {f}");
    }
}

/// Compact diff-style line for a single result.
pub fn render_item_line(it: &NfoItem) -> String {
    let (mark, status) = match it.status.as_str() {
        "ok" => ("+", "ok"),
        "miss" => ("?", "miss"),
        "skip" => ("~", "skip"),
        "no-code" => ("-", "no-code"),
        _ => ("!", "error"),
    };
    let code = it.code.as_deref().unwrap_or("-");
    format!("{mark:<3} {status:<7} {:<12} {}", code, it.detail)
}
