//! Built-in concurrent HLS segment downloader with resume and progress bar.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use color_eyre::eyre::{bail, Result};
use indicatif::{ProgressBar, ProgressDrawTarget, ProgressStyle};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use super::http::{is_valid_ts_file, segment_path, write_segment_atomic, SegmentFetcher};
use super::resolve::SegmentSpec;

pub struct BuiltinStats {
    pub resumed: usize,
}

pub async fn download_segments(
    fetcher: Arc<SegmentFetcher>,
    segments: &[SegmentSpec],
    part_dir: &Path,
    concurrency: usize,
    show_progress: bool,
) -> Result<BuiltinStats> {
    let total = segments.len();
    let workers = concurrency.clamp(1, 64);

    let mut pending = Vec::with_capacity(total);
    let mut resumed = 0usize;
    for seg in segments {
        let dest = segment_path(part_dir, seg.index);
        if is_valid_ts_file(&dest) {
            resumed += 1;
        } else {
            pending.push(seg.clone());
        }
    }

    if pending.is_empty() {
        return Ok(BuiltinStats { resumed });
    }

    let bar = if show_progress {
        let pb = ProgressBar::with_draw_target(Some(total as u64), ProgressDrawTarget::stderr());
        let style = ProgressStyle::with_template(
            "{spinner:.cyan} [{elapsed_precise}] [{bar:32.cyan/blue}] {pos}/{len} ({percent}%) {msg} eta {eta}",
        )
        .unwrap_or_else(|_| ProgressStyle::default_bar())
        .progress_chars("█▓░");
        pb.set_style(style);
        pb.enable_steady_tick(Duration::from_millis(120));
        pb.set_position(resumed as u64);
        pb.reset_eta();
        if resumed > 0 {
            pb.set_message(format!("resumed {resumed}"));
        }
        Some(pb)
    } else {
        None
    };

    let sem = Arc::new(Semaphore::new(workers));
    let bytes_dl = Arc::new(AtomicU64::new(0));
    let cancelled = Arc::new(AtomicBool::new(false));
    let started = Instant::now();
    let part_dir = part_dir.to_path_buf();

    let mut set: JoinSet<Result<u64>> = JoinSet::new();
    for seg in pending {
        let permit_sem = Arc::clone(&sem);
        let fetcher = Arc::clone(&fetcher);
        let part_dir = part_dir.clone();
        let cancelled = Arc::clone(&cancelled);
        let bytes_dl = Arc::clone(&bytes_dl);
        let bar = bar.clone();

        set.spawn(async move {
            let _permit = permit_sem
                .acquire_owned()
                .await
                .map_err(|_| color_eyre::eyre::eyre!("download worker pool closed"))?;
            if cancelled.load(Ordering::Relaxed) {
                return Ok(0);
            }

            let data = fetcher.fetch(&seg).await?;
            let len = data.len() as u64;
            let dest = segment_path(&part_dir, seg.index);
            write_segment_atomic(&dest, &data).await?;

            let total_bytes = bytes_dl.fetch_add(len, Ordering::Relaxed) + len;
            if let Some(pb) = &bar {
                pb.inc(1);
                let elapsed = started.elapsed().as_secs_f64().max(0.001);
                let rate = (total_bytes as f64 / elapsed) as u64;
                pb.set_message(format!(
                    "{} · {}/s",
                    format_bytes(total_bytes),
                    format_bytes(rate)
                ));
            }
            Ok(len)
        });
    }

    let mut first_err: Option<color_eyre::eyre::Report> = None;
    let mut interrupted = false;

    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c(), if !interrupted => {
                interrupted = true;
                cancelled.store(true, Ordering::SeqCst);
                set.abort_all();
                break;
            }
            next = set.join_next() => {
                match next {
                    Some(Ok(Ok(_))) => {}
                    Some(Ok(Err(e))) => {
                        if first_err.is_none() {
                            first_err = Some(e);
                            cancelled.store(true, Ordering::SeqCst);
                            set.abort_all();
                        }
                    }
                    Some(Err(e)) if !e.is_cancelled() => {
                        if first_err.is_none() {
                            first_err = Some(color_eyre::eyre::eyre!("download task panicked: {e}"));
                            cancelled.store(true, Ordering::SeqCst);
                            set.abort_all();
                        }
                    }
                    Some(Err(_)) => {}
                    None => break,
                }
            }
        }
    }

    // Drain any aborted tasks cleanly.
    while set.join_next().await.is_some() {}

    if let Some(pb) = bar {
        if interrupted || first_err.is_some() {
            pb.abandon();
        } else {
            let total_bytes = bytes_dl.load(Ordering::Relaxed);
            let elapsed = started.elapsed().as_secs_f64().max(0.001);
            let rate = (total_bytes as f64 / elapsed) as u64;
            pb.finish_with_message(format!(
                "{} · {}/s",
                format_bytes(total_bytes),
                format_bytes(rate)
            ));
        }
    }

    if interrupted {
        bail!(
            "download interrupted — partial segments kept in {} (re-run the same command to resume)",
            part_dir.display()
        );
    }
    if let Some(err) = first_err {
        return Err(err);
    }

    Ok(BuiltinStats { resumed })
}

pub fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

    let b = bytes as f64;
    if b >= GIB {
        format!("{:.2} GiB", b / GIB)
    } else if b >= MIB {
        format!("{:.1} MiB", b / MIB)
    } else if b >= KIB {
        format!("{:.0} KiB", b / KIB)
    } else {
        format!("{bytes} B")
    }
}
