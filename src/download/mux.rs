//! Remux downloaded MPEG-TS segments into `.mp4` or `.mkv` via `ffmpeg`.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use color_eyre::eyre::{bail, Context, Result};
use tokio::process::Command;

use crate::cli::DownloadFormat;
use crate::players::find_on_path;

use super::http::{is_null_bridge_file, segment_filename, segment_path};

/// Locate `ffmpeg` on `PATH`. Called upfront before downloading segments so
/// users never download gigabytes only to discover `ffmpeg` is missing.
pub fn resolve_ffmpeg_path() -> Result<PathBuf> {
    find_on_path("ffmpeg").ok_or_else(|| {
        color_eyre::eyre::eyre!(
            "`ffmpeg` not found on PATH — install ffmpeg to remux streams into mp4/mkv"
        )
    })
}

/// Concatenate `seg_000000.ts`..`seg_{N-1}.ts` inside `part_dir` and remux
/// losslessly (`-c copy`) into `dest` via an atomic temporary file rename.
pub async fn remux(
    ffmpeg: &Path,
    part_dir: &Path,
    segment_count: usize,
    dest: &Path,
    format: DownloadFormat,
) -> Result<u64> {
    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .wrap_err_with(|| format!("could not create {}", parent.display()))?;
    }

    let concat_path = part_dir.join("concat.txt");
    let mut list = String::with_capacity(segment_count * 24);
    let mut included = 0usize;
    for i in 0..segment_count {
        // Omit 188-byte TS_NULL_PACKET gap markers from ffmpeg concat: ffmpeg's
        // concat demuxer aborts on a PAT/PMT-less null packet and would silently
        // truncate every segment after the gap.
        let seg = segment_path(part_dir, i);
        if is_null_bridge_file(&seg) {
            continue;
        }
        list.push_str("file '");
        list.push_str(&segment_filename(i));
        list.push_str("'\n");
        included += 1;
    }
    if included == 0 {
        bail!("no media segments available to remux in {}", part_dir.display());
    }
    tokio::fs::write(&concat_path, &list)
        .await
        .wrap_err_with(|| format!("could not write {}", concat_path.display()))?;

    let tmp_dest = temp_mux_path(dest, format);
    let args = build_ffmpeg_args(&concat_path, &tmp_dest, format);

    let output = Command::new(ffmpeg)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .output()
        .await
        .with_context(|| format!("could not run ffmpeg at {}", ffmpeg.display()))?;

    if !output.status.success() {
        let _ = tokio::fs::remove_file(&tmp_dest).await;
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        if stderr.is_empty() {
            bail!("ffmpeg remux failed with status {}", output.status);
        }
        bail!("ffmpeg remux failed: {stderr}");
    }

    tokio::fs::rename(&tmp_dest, dest).await.wrap_err_with(|| {
        format!(
            "could not move remuxed video {} -> {}",
            tmp_dest.display(),
            dest.display()
        )
    })?;

    let meta = tokio::fs::metadata(dest)
        .await
        .wrap_err_with(|| format!("could not stat {}", dest.display()))?;
    Ok(meta.len())
}

fn temp_mux_path(dest: &Path, format: DownloadFormat) -> PathBuf {
    let stem = dest
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("video");
    dest.with_file_name(format!(".{stem}.muxing.{}", format.ext()))
}

pub fn build_ffmpeg_args(
    concat_path: &Path,
    output_path: &Path,
    format: DownloadFormat,
) -> Vec<String> {
    let mut args = vec![
        "-hide_banner".to_string(),
        "-loglevel".to_string(),
        "error".to_string(),
        "-y".to_string(),
        "-f".to_string(),
        "concat".to_string(),
        "-safe".to_string(),
        "0".to_string(),
        "-i".to_string(),
        concat_path.display().to_string(),
        "-c".to_string(),
        "copy".to_string(),
    ];

    match format {
        DownloadFormat::Mp4 => {
            args.extend([
                "-bsf:a".to_string(),
                "aac_adtstoasc".to_string(),
                "-movflags".to_string(),
                "+faststart".to_string(),
                "-f".to_string(),
                "mp4".to_string(),
            ]);
        }
        DownloadFormat::Mkv => {
            args.extend(["-f".to_string(), "matroska".to_string()]);
        }
    }

    args.push(output_path.display().to_string());
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mp4_args_include_faststart_and_adts_filter() {
        let args = build_ffmpeg_args(
            Path::new("/tmp/concat.txt"),
            Path::new("/tmp/out.mp4"),
            DownloadFormat::Mp4,
        );
        assert!(args.contains(&"aac_adtstoasc".to_string()));
        assert!(args.contains(&"+faststart".to_string()));
        assert!(args.contains(&"mp4".to_string()));
        assert_eq!(args.last().unwrap(), "/tmp/out.mp4");
    }

    #[test]
    fn mkv_args_use_matroska_without_mp4_flags() {
        let args = build_ffmpeg_args(
            Path::new("/tmp/concat.txt"),
            Path::new("/tmp/out.mkv"),
            DownloadFormat::Mkv,
        );
        assert!(args.contains(&"matroska".to_string()));
        assert!(!args.contains(&"+faststart".to_string()));
        assert!(!args.contains(&"aac_adtstoasc".to_string()));
        assert_eq!(args.last().unwrap(), "/tmp/out.mkv");
    }
}
