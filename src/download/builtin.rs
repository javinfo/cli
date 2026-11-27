//! Built-in concurrent HLS segment downloader with resume, progress bar,
//! end-of-run deferred retry queue, fallback variant substitution, and bounded
//! gap bridging.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use color_eyre::eyre::{bail, Result};
use indicatif::{ProgressBar, ProgressDrawTarget, ProgressStyle};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use tracing::warn;

use crate::serve::hls;

use super::http::{
    is_valid_ts_file, max_consecutive_run, max_total_gaps, segment_path, within_gap_budget,
    write_segment_atomic, BridgedSegments, DeferredOutcome, SegmentFetcher, SegmentReport,
    SubstitutedSegment, MAX_CONSECUTIVE_GAPS,
};
use super::resolve::SegmentSpec;

pub struct BuiltinStats {
    pub resumed: usize,
    pub report: SegmentReport,
}

enum Pass1Event {
    Downloaded { retried: bool },
    Deferred {
        seg: SegmentSpec,
        bucket_punish: bool,
        bridgeable: bool,
    },
    Cancelled,
}

enum Pass2Event {
    RetriedPrimary,
    Substituted {
        index: usize,
        from_variant: String,
        host: String,
    },
    Unrecovered {
        index: usize,
        err: color_eyre::eyre::Report,
        bridgeable: bool,
    },
    Cancelled,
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
        return Ok(BuiltinStats {
            resumed,
            report: SegmentReport::default(),
        });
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

    let bytes_dl = Arc::new(AtomicU64::new(0));
    let cancelled = Arc::new(AtomicBool::new(false));
    let started = Instant::now();
    let part_dir_buf = part_dir.to_path_buf();

    let mut retried_segments = 0usize;
    let mut deferred: Vec<(SegmentSpec, bool, bool)> = Vec::new();
    let mut interrupted = false;
    let mut fatal_io_err: Option<color_eyre::eyre::Report> = None;

    // -------------------------------------------------------------------------
    // Pass 1: fast primary fetch across all pending segments.
    // Failed segments are re-queued to the end of the run rather than aborting.
    // -------------------------------------------------------------------------
    {
        let sem = Arc::new(Semaphore::new(workers));
        let mut set: JoinSet<Result<Pass1Event>> = JoinSet::new();

        for seg in pending {
            let permit_sem = Arc::clone(&sem);
            let fetcher = Arc::clone(&fetcher);
            let part_dir = part_dir_buf.clone();
            let cancelled = Arc::clone(&cancelled);
            let bytes_dl = Arc::clone(&bytes_dl);
            let bar = bar.clone();

            set.spawn(async move {
                let _permit = permit_sem
                    .acquire_owned()
                    .await
                    .map_err(|_| color_eyre::eyre::eyre!("download worker pool closed"))?;
                if cancelled.load(Ordering::Relaxed) {
                    return Ok(Pass1Event::Cancelled);
                }

                match fetcher.fetch_primary_initial(&seg).await {
                    Ok(hit) => {
                        let len = hit.bytes.len() as u64;
                        let dest = segment_path(&part_dir, seg.index);
                        write_segment_atomic(&dest, &hit.bytes).await?;

                        let total_bytes = bytes_dl.fetch_add(len, Ordering::Relaxed) + len;
                        if let Some(pb) = &bar {
                            pb.inc(1);
                            update_rate_message(pb, total_bytes, started);
                        }
                        Ok(Pass1Event::Downloaded {
                            retried: hit.retried,
                        })
                    }
                    Err(fail) => {
                        warn!(
                            seg = seg.index,
                            "segment failed on initial pass; deferring to end of run: {}",
                            fail.err
                        );
                        Ok(Pass1Event::Deferred {
                            seg,
                            bucket_punish: fail.bucket_punish,
                            bridgeable: fail.bridgeable,
                        })
                    }
                }
            });
        }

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
                        Some(Ok(Ok(Pass1Event::Downloaded { retried }))) => {
                            if retried {
                                retried_segments += 1;
                            }
                        }
                        Some(Ok(Ok(Pass1Event::Deferred {
                            seg,
                            bucket_punish,
                            bridgeable,
                        }))) => {
                            deferred.push((seg, bucket_punish, bridgeable));
                        }
                        Some(Ok(Ok(Pass1Event::Cancelled))) => {}
                        Some(Ok(Err(e))) => {
                            // Local I/O error writing segment to disk — abort immediately.
                            if fatal_io_err.is_none() {
                                fatal_io_err = Some(e);
                                cancelled.store(true, Ordering::SeqCst);
                                set.abort_all();
                            }
                        }
                        Some(Err(e)) if !e.is_cancelled() => {
                            if fatal_io_err.is_none() {
                                fatal_io_err = Some(color_eyre::eyre::eyre!("download task panicked: {e}"));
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
        while set.join_next().await.is_some() {}
    }

    if interrupted {
        if let Some(pb) = bar {
            pb.abandon();
        }
        bail!(
            "download interrupted — partial segments kept in {} (re-run the same command to resume)",
            part_dir.display()
        );
    }
    if let Some(err) = fatal_io_err {
        if let Some(pb) = bar {
            pb.abandon();
        }
        return Err(err);
    }

    // -------------------------------------------------------------------------
    // Pass 2: deferred retry + fallback ladder on segments that missed Pass 1.
    // -------------------------------------------------------------------------
    let mut substituted_segments: Vec<SubstitutedSegment> = Vec::new();
    let mut unrecovered: Vec<(usize, color_eyre::eyre::Report, bool)> = Vec::new();

    if !deferred.is_empty() {
        deferred.sort_by_key(|(seg, _, _)| seg.index);
        if let Some(pb) = &bar {
            pb.set_message(format!("retrying {} deferred segment(s)…", deferred.len()));
        }

        let retry_workers = workers.min(4);
        let sem = Arc::new(Semaphore::new(retry_workers));
        let mut set: JoinSet<Result<Pass2Event>> = JoinSet::new();

        for (seg, initial_bp, initial_bridgeable) in deferred {
            let permit_sem = Arc::clone(&sem);
            let fetcher = Arc::clone(&fetcher);
            let part_dir = part_dir_buf.clone();
            let cancelled = Arc::clone(&cancelled);
            let bytes_dl = Arc::clone(&bytes_dl);
            let bar = bar.clone();

            set.spawn(async move {
                let _permit = permit_sem
                    .acquire_owned()
                    .await
                    .map_err(|_| color_eyre::eyre::eyre!("retry worker pool closed"))?;
                if cancelled.load(Ordering::Relaxed) {
                    return Ok(Pass2Event::Cancelled);
                }

                match fetcher
                    .fetch_deferred(&seg, initial_bp, initial_bridgeable)
                    .await
                {
                    DeferredOutcome::RetriedPrimary(bytes) => {
                        let len = bytes.len() as u64;
                        let dest = segment_path(&part_dir, seg.index);
                        write_segment_atomic(&dest, &bytes).await?;
                        let total_bytes = bytes_dl.fetch_add(len, Ordering::Relaxed) + len;
                        if let Some(pb) = &bar {
                            pb.inc(1);
                            update_rate_message(pb, total_bytes, started);
                        }
                        Ok(Pass2Event::RetriedPrimary)
                    }
                    DeferredOutcome::Substituted {
                        bytes,
                        from_variant,
                        host,
                    } => {
                        let len = bytes.len() as u64;
                        let dest = segment_path(&part_dir, seg.index);
                        write_segment_atomic(&dest, &bytes).await?;
                        let total_bytes = bytes_dl.fetch_add(len, Ordering::Relaxed) + len;
                        if let Some(pb) = &bar {
                            pb.inc(1);
                            update_rate_message(pb, total_bytes, started);
                        }
                        Ok(Pass2Event::Substituted {
                            index: seg.index,
                            from_variant,
                            host,
                        })
                    }
                    DeferredOutcome::Unrecovered { err, bridgeable } => {
                        Ok(Pass2Event::Unrecovered {
                            index: seg.index,
                            err,
                            bridgeable,
                        })
                    }
                }
            });
        }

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
                        Some(Ok(Ok(Pass2Event::RetriedPrimary))) => {
                            retried_segments += 1;
                        }
                        Some(Ok(Ok(Pass2Event::Substituted {
                            index,
                            from_variant,
                            host,
                        }))) => {
                            substituted_segments.push(SubstitutedSegment {
                                index,
                                from_variant,
                                host,
                            });
                        }
                        Some(Ok(Ok(Pass2Event::Unrecovered {
                            index,
                            err,
                            bridgeable,
                        }))) => {
                            unrecovered.push((index, err, bridgeable));
                        }
                        Some(Ok(Ok(Pass2Event::Cancelled))) => {}
                        Some(Ok(Err(e))) => {
                            if fatal_io_err.is_none() {
                                fatal_io_err = Some(e);
                                cancelled.store(true, Ordering::SeqCst);
                                set.abort_all();
                            }
                        }
                        Some(Err(e)) if !e.is_cancelled() => {
                            if fatal_io_err.is_none() {
                                fatal_io_err = Some(color_eyre::eyre::eyre!("retry task panicked: {e}"));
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
        while set.join_next().await.is_some() {}
    }

    if interrupted {
        if let Some(pb) = bar {
            pb.abandon();
        }
        bail!(
            "download interrupted — partial segments kept in {} (re-run the same command to resume)",
            part_dir.display()
        );
    }
    if let Some(err) = fatal_io_err {
        if let Some(pb) = bar {
            pb.abandon();
        }
        return Err(err);
    }

    // -------------------------------------------------------------------------
    // Step 4 & 5: bounded gap bridging on sorted unrecovered segments, or abort.
    // -------------------------------------------------------------------------
    let mut bridged_indexes: Vec<usize> = Vec::new();
    if !unrecovered.is_empty() {
        unrecovered.sort_by_key(|(idx, _, _)| *idx);
        let indexes: Vec<usize> = unrecovered.iter().map(|(idx, _, _)| *idx).collect();
        let all_bridgeable = unrecovered.iter().all(|(_, _, b)| *b);

        if all_bridgeable && within_gap_budget(&indexes, total) {
            for (idx, err, _) in &unrecovered {
                warn!(
                    seg = *idx,
                    "all variants failed; bridging gap with null TS marker: {err}"
                );
                let dest = segment_path(part_dir, *idx);
                write_segment_atomic(&dest, &hls::TS_NULL_PACKET).await?;
                if let Some(pb) = &bar {
                    pb.inc(1);
                }
                bridged_indexes.push(*idx);
            }
        } else {
            if let Some(pb) = bar {
                pb.abandon();
            }
            let consec = max_consecutive_run(&indexes);
            let max_tot = max_total_gaps(total);
            let sample: Vec<String> = indexes.iter().take(5).map(|i| i.to_string()).collect();
            let suffix = if indexes.len() > 5 { ", …" } else { "" };
            let first_err = &unrecovered[0].1;
            bail!(
                "{} segment(s) failed after retries and fallbacks [#{}{suffix}] (max consecutive: {consec}/{MAX_CONSECUTIVE_GAPS}, max total: {}/{max_tot}) — last error: {first_err} — partial segments kept in {}",
                indexes.len(),
                sample.join(", #"),
                indexes.len(),
                part_dir.display()
            );
        }
    }

    substituted_segments.sort_by_key(|s| s.index);

    if let Some(pb) = bar {
        let total_bytes = bytes_dl.load(Ordering::Relaxed);
        let elapsed = started.elapsed().as_secs_f64().max(0.001);
        let rate = (total_bytes as f64 / elapsed) as u64;
        pb.finish_with_message(format!(
            "{} · {}/s",
            format_bytes(total_bytes),
            format_bytes(rate)
        ));
    }

    Ok(BuiltinStats {
        resumed,
        report: SegmentReport {
            retried_segments,
            substituted_segments,
            bridged_segments: BridgedSegments {
                count: bridged_indexes.len(),
                indexes: bridged_indexes,
            },
            failed_segments: Vec::new(),
        },
    })
}

fn update_rate_message(pb: &ProgressBar, total_bytes: u64, started: Instant) {
    let elapsed = started.elapsed().as_secs_f64().max(0.001);
    let rate = (total_bytes as f64 / elapsed) as u64;
    pb.set_message(format!(
        "{} · {}/s",
        format_bytes(total_bytes),
        format_bytes(rate)
    ));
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
