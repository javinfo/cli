//! Optional `aria2c` external downloader backed by an in-process ephemeral
//! loopback relay.
//!
//! Routing segments through `127.0.0.1:0` solves three upstream constraints
//! transparently while still letting `aria2c` manage concurrency, retries,
//! bandwidth limits, file allocation, and custom user flags:
//! 1. MissAV's Cloudflare WAF rejects `aria2c`'s GnuTLS/HTTP1.1 fingerprint with
//!    403, whereas our `reqwest` HTTP/2 + rustls client passes.
//! 2. Unmigrated `surrit.com` segments get automatic `alt_bases` fallback and
//!    bounded `BucketPunish` null-packet bridging.
//! 3. Sextb segments get their fake PNG headers stripped before hitting disk.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Path as AxumPath, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use color_eyre::eyre::{bail, Context, Result};
use tokio::net::TcpListener;
use tokio::process::Command;
use tokio::sync::oneshot;
use tracing::{debug, error};

use crate::config::expand_tilde;
use crate::players::find_on_path;

use super::http::{
    is_completed_segment_file, is_valid_ts_file, segment_filename, segment_path, SegmentFetcher,
    SegmentReport,
};
use super::resolve::SegmentSpec;

#[derive(Debug, Clone)]
pub struct Aria2cOptions {
    pub exe: PathBuf,
    pub concurrency: usize,
    pub connections: Option<u8>,
    pub split: Option<u8>,
    pub min_split_size: Option<String>,
    pub limit: Option<String>,
    pub extra_args: Vec<String>,
    pub quiet: bool,
}

pub struct Aria2cStats {
    pub resumed: usize,
    pub report: SegmentReport,
}

#[derive(Clone)]
struct RelayState {
    fetcher: Arc<SegmentFetcher>,
    segments: Arc<Vec<SegmentSpec>>,
}

/// Locate `aria2c`: CLI flag → config `download.aria2c_path` → `PATH`.
pub fn resolve_aria2c_path(
    cli_path: Option<&Path>,
    config_path: Option<&str>,
) -> Result<PathBuf> {
    if let Some(p) = cli_path {
        let expanded = expand_tilde(&p.to_string_lossy());
        if expanded.is_file() {
            return Ok(expanded);
        }
        bail!(
            "aria2c not found at `{}` — check `--aria2c-path`",
            expanded.display()
        );
    }

    if let Some(raw) = config_path.map(str::trim).filter(|s| !s.is_empty()) {
        let expanded = expand_tilde(raw);
        if expanded.is_file() {
            return Ok(expanded);
        }
    }

    if let Some(found) = find_on_path("aria2c") {
        return Ok(found);
    }

    bail!("`aria2c` not found on PATH — install aria2 or pass `--aria2c-path <PATH>`");
}

pub async fn download_segments(
    fetcher: Arc<SegmentFetcher>,
    segments: Vec<SegmentSpec>,
    part_dir: &Path,
    opts: &Aria2cOptions,
) -> Result<Aria2cStats> {
    let mut pending = Vec::new();
    let mut resumed = 0usize;
    for seg in &segments {
        let dest = segment_path(part_dir, seg.index);
        if is_valid_ts_file(&dest) {
            resumed += 1;
        } else {
            pending.push(seg.index);
        }
    }

    if pending.is_empty() {
        return Ok(Aria2cStats {
            resumed,
            report: SegmentReport::default(),
        });
    }

    // Start ephemeral loopback relay on 127.0.0.1:0.
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .wrap_err("could not bind local loopback relay for aria2c")?;
    let addr = listener.local_addr()?;

    let relay_state = RelayState {
        fetcher: Arc::clone(&fetcher),
        segments: Arc::new(segments),
    };
    let app = Router::new()
        .route("/seg/{index}", get(serve_segment))
        .with_state(relay_state);

    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let server_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            })
            .await;
    });

    // Write aria2c input file for remaining segments.
    let input_path = part_dir.join("aria2c.txt");
    let mut input_body = String::with_capacity(pending.len() * 64);
    for idx in &pending {
        input_body.push_str(&format!(
            "http://{addr}/seg/{idx}\n  out={}\n",
            segment_filename(*idx)
        ));
    }
    tokio::fs::write(&input_path, &input_body)
        .await
        .wrap_err_with(|| format!("could not write aria2c input file {}", input_path.display()))?;

    let log_path = clear_aria2c_log(part_dir).await;
    let args = build_aria2c_args(part_dir, &input_path, opts);
    debug!(exe = %opts.exe.display(), ?args, "spawning aria2c");

    let mut cmd = Command::new(&opts.exe);
    cmd.args(&args).kill_on_drop(true).stdin(Stdio::null());
    if opts.quiet {
        cmd.stdout(Stdio::null()).stderr(Stdio::piped());
    } else {
        cmd.stdout(Stdio::inherit()).stderr(Stdio::inherit());
    }

    let mut child = cmd.spawn().with_context(|| {
        format!(
            "could not start aria2c at {} — is it installed and executable?",
            opts.exe.display()
        )
    })?;

    let status = tokio::select! {
        _ = tokio::signal::ctrl_c() => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            let _ = shutdown_tx.send(());
            let _ = server_handle.await;
            bail!(
                "download interrupted — partial segments kept in {} (re-run the same command to resume)",
                part_dir.display()
            );
        }
        res = child.wait() => {
            res.wrap_err("failed waiting for aria2c process")?
        }
    };

    let _ = shutdown_tx.send(());
    let _ = server_handle.await;

    if !status.success() {
        let code = status
            .code()
            .map(|c| c.to_string())
            .unwrap_or_else(|| "signal".into());
        let details = tokio::fs::read_to_string(&log_path)
            .await
            .ok()
            .map(|text| extract_aria2c_log_errors(&text))
            .filter(|lines| !lines.is_empty())
            .map(|lines| format!("\n{}", lines.join("\n")))
            .unwrap_or_default();
        bail!(
            "aria2c exited with status {code} — partial segments kept in {} (re-run to resume){details}",
            part_dir.display()
        );
    }

    // Verify all requested segments arrived intact (including intentionally bridged gaps).
    let mut missing = Vec::new();
    for idx in pending {
        let path = segment_path(part_dir, idx);
        if !is_completed_segment_file(&path) {
            missing.push(idx);
        }
    }
    if !missing.is_empty() {
        bail!(
            "aria2c finished but {} segment(s) are missing or invalid (first: #{}) — re-run to retry",
            missing.len(),
            missing[0]
        );
    }

    Ok(Aria2cStats {
        resumed,
        report: fetcher.relay_report(),
    })
}

async fn serve_segment(
    State(state): State<RelayState>,
    AxumPath(index): AxumPath<usize>,
) -> Response {
    let Some(seg) = state.segments.get(index) else {
        return (StatusCode::NOT_FOUND, "unknown segment").into_response();
    };

    match state.fetcher.fetch(seg).await {
        Ok(buf) => {
            let len = buf.len();
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "video/mp2t")
                .header(header::CONTENT_LENGTH, len.to_string())
                .body(Body::from(buf))
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
        }
        Err(e) => {
            error!(seg = index, "aria2c relay segment fetch failed: {e:#}");
            (StatusCode::BAD_GATEWAY, e.to_string()).into_response()
        }
    }
}

async fn clear_aria2c_log(part_dir: &Path) -> PathBuf {
    let log_path = part_dir.join("aria2c.log");
    let _ = tokio::fs::remove_file(&log_path).await;
    log_path
}

const MAX_LOG_ERROR_LINES: usize = 5;

/// Extract up to 5 unique lines containing `ERROR` or `errorCode` from `aria2c.log`.
pub fn extract_aria2c_log_errors(log_text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in log_text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || !(trimmed.contains("ERROR") || trimmed.contains("errorCode")) {
            continue;
        }
        if !out.iter().any(|existing: &String| existing == trimmed) {
            out.push(trimmed.to_string());
            if out.len() >= MAX_LOG_ERROR_LINES {
                break;
            }
        }
    }
    out
}

pub fn build_aria2c_args(part_dir: &Path, input_path: &Path, opts: &Aria2cOptions) -> Vec<String> {
    let j = opts.concurrency.clamp(1, 64);
    let x = opts.connections.unwrap_or(16).clamp(1, 16);
    let log_path = part_dir.join("aria2c.log");

    let mut args = vec![
        format!("--dir={}", part_dir.display()),
        format!("--input-file={}", input_path.display()),
        format!("--log={}", log_path.display()),
        "--log-level=error".to_string(),
        "--no-proxy=127.0.0.1,localhost".to_string(),
        "--allow-overwrite=true".to_string(),
        "--auto-file-renaming=false".to_string(),
        "--continue=true".to_string(),
        format!("--max-concurrent-downloads={j}"),
        format!("--max-connection-per-server={x}"),
        "--max-tries=5".to_string(),
        "--retry-wait=2".to_string(),
        "--console-log-level=warn".to_string(),
        "--download-result=hide".to_string(),
    ];

    if let Some(s) = opts.split {
        args.push(format!("--split={}", s.max(1)));
    }
    if let Some(sz) = opts
        .min_split_size
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        args.push(format!("--min-split-size={sz}"));
    }
    if let Some(rate) = opts
        .limit
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        args.push(format!("--max-overall-download-limit={rate}"));
    }
    if opts.quiet {
        args.push("--quiet=true".to_string());
    }

    // Config + CLI extra args go last so user overrides always win.
    args.extend(opts.extra_args.iter().cloned());
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_aria2c_args_with_user_overrides_last() {
        let opts = Aria2cOptions {
            exe: PathBuf::from("/usr/bin/aria2c"),
            concurrency: 12,
            connections: Some(8),
            split: Some(4),
            min_split_size: Some("1M".into()),
            limit: Some("10M".into()),
            extra_args: vec!["--retry-wait=5".into(), "--file-allocation=none".into()],
            quiet: false,
        };
        let args = build_aria2c_args(Path::new("/tmp/part"), Path::new("/tmp/part/aria2c.txt"), &opts);
        assert!(args.contains(&"--max-concurrent-downloads=12".to_string()));
        assert!(args.contains(&"--max-connection-per-server=8".to_string()));
        assert!(args.contains(&"--split=4".to_string()));
        assert!(args.contains(&"--min-split-size=1M".to_string()));
        assert!(args.contains(&"--max-overall-download-limit=10M".to_string()));
        assert!(args.contains(&"--no-proxy=127.0.0.1,localhost".to_string()));
        assert!(args.contains(&"--log=/tmp/part/aria2c.log".to_string()));
        assert!(args.contains(&"--log-level=error".to_string()));
        let log_idx = args.iter().position(|a| a == "--log=/tmp/part/aria2c.log").unwrap();
        assert!(log_idx < args.len() - 2);
        assert_eq!(args[args.len() - 2], "--retry-wait=5");
        assert_eq!(args[args.len() - 1], "--file-allocation=none");
    }

    #[test]
    fn extracts_unique_error_lines_from_aria2c_log() {
        let log = "\
2026-01-01 00:00:00 [INFO] starting download
2026-01-01 00:00:01 [ERROR] CUID#7 - Download aborted. URI=http://127.0.0.1/seg/1
2026-01-01 00:00:01 [ERROR] CUID#7 - Download aborted. URI=http://127.0.0.1/seg/1
2026-01-01 00:00:02 [NOTICE] errorCode=22 HTTP/1.1 502 Bad Gateway
2026-01-01 00:00:03 [ERROR] err 2
2026-01-01 00:00:04 [ERROR] err 3
2026-01-01 00:00:05 [ERROR] err 4
2026-01-01 00:00:06 [ERROR] err 5
";
        let errs = extract_aria2c_log_errors(log);
        assert_eq!(errs.len(), 5);
        assert_eq!(
            errs[0],
            "2026-01-01 00:00:01 [ERROR] CUID#7 - Download aborted. URI=http://127.0.0.1/seg/1"
        );
        assert_eq!(
            errs[1],
            "2026-01-01 00:00:02 [NOTICE] errorCode=22 HTTP/1.1 502 Bad Gateway"
        );
        assert!(!errs.iter().any(|l| l.contains("err 5")));
    }

    #[tokio::test]
    async fn clears_stale_aria2c_log_before_run() {
        let dir = std::env::temp_dir().join(format!(
            "javinfo-aria2c-log-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        tokio::fs::create_dir_all(&dir).await.unwrap();
        let log_path = dir.join("aria2c.log");
        tokio::fs::write(&log_path, "[ERROR] stale error from prior run\n")
            .await
            .unwrap();

        let cleared = clear_aria2c_log(&dir).await;
        assert_eq!(cleared, log_path);
        assert!(!cleared.exists());

        // Calling again when absent succeeds cleanly.
        let cleared_again = clear_aria2c_log(&dir).await;
        assert_eq!(cleared_again, log_path);
        assert!(!cleared_again.exists());

        let _ = tokio::fs::remove_dir_all(&dir).await;
    }
}
