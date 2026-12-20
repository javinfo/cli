//! `/vision/*` commands.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use clap::{Args, Subcommand, ValueEnum};
use color_eyre::eyre::{bail, Result};
use serde::Serialize;
use tracing::{info, warn};

use crate::api::{
    JavinfoClient, VisionCallMeta, VisionClipResponse, VisionFeedbackRequest,
    VisionFeedbackResponse, VisionImageResponse, VisionMovie,
};
use crate::download::sanitize_code;
use crate::nfo::art::write_atomic;

#[derive(Debug, Args)]
pub struct VisionArgs {
    /// Output raw JSON response.
    #[arg(long, global = true)]
    pub json: bool,

    #[command(subcommand)]
    pub command: VisionCommand,
}

#[derive(Debug, Subcommand)]
pub enum VisionCommand {
    /// Identify a title from a still image (`POST /vision/image`).
    Image {
        /// Path to an image file (<= 15 MiB).
        file: PathBuf,

        /// Download matched frame thumbnails into this directory.
        #[arg(long, value_name = "DIR")]
        save_frames: Option<PathBuf>,
    },

    /// Identify a title from a short video clip (`POST /vision/clip`).
    Clip {
        /// Path to a video clip file (<= 50 MiB).
        file: PathBuf,
    },

    /// Download a signed matched-frame thumbnail (`GET /vision/frame/...`).
    Frame {
        /// Frame URL or `/vision/frame/...` path.
        url: String,

        /// Destination file path.
        out: PathBuf,
    },

    /// Submit match feedback (`POST /vision/feedback`).
    Feedback {
        /// Request ID from `x-request-id` header of a prior vision call.
        request_id: String,

        /// Verdict for the match.
        #[arg(value_enum)]
        verdict: VisionVerdict,

        /// Optional vision endpoint mode.
        #[arg(long, value_enum)]
        mode: Option<VisionMode>,

        /// Predicted code returned by the API.
        #[arg(long)]
        predicted: Option<String>,

        /// Expected true code (when verdict is `wrong`).
        #[arg(long)]
        expected: Option<String>,

        /// Optional free-form note.
        #[arg(long)]
        note: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum VisionVerdict {
    Correct,
    Wrong,
}

impl VisionVerdict {
    fn as_str(self) -> &'static str {
        match self {
            Self::Correct => "correct",
            Self::Wrong => "wrong",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum VisionMode {
    Image,
    Clip,
}

impl VisionMode {
    fn as_str(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Clip => "clip",
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct VisionImageJson {
    response: VisionImageResponse,
    meta: VisionCallMeta,
    #[serde(skip_serializing_if = "Option::is_none")]
    saved_frames: Option<Vec<String>>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct VisionClipJson {
    response: VisionClipResponse,
    meta: VisionCallMeta,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct VisionFrameJson {
    path: String,
    bytes: usize,
    timestamp_s: Option<f64>,
}

pub async fn run(args: VisionArgs) -> Result<()> {
    match args.command {
        VisionCommand::Image { file, save_frames } => {
            let client = JavinfoClient::from_config()?;
            info!(file = %file.display(), "POST /vision/image");
            let (resp, meta) = client.vision_image(&file).await?;

            let (per_frame_saved, saved_list) = match save_frames {
                Some(ref dir) => {
                    let per = download_matched_frames(dir, &resp).await?;
                    let list: Vec<String> = per
                        .iter()
                        .filter_map(|p| p.as_ref().map(|path| path.display().to_string()))
                        .collect();
                    (per, Some(list))
                }
                None => (Vec::new(), None),
            };

            if args.json {
                let wrapped = VisionImageJson {
                    response: resp,
                    meta,
                    saved_frames: saved_list,
                };
                println!("{}", serde_json::to_string_pretty(&wrapped)?);
                return Ok(());
            }

            print!("{}", format_image_response(&resp, &meta, &per_frame_saved));
        }

        VisionCommand::Clip { file } => {
            let client = JavinfoClient::from_config()?;
            info!(file = %file.display(), "POST /vision/clip");
            let (resp, meta) = client.vision_clip(&file).await?;

            if args.json {
                let wrapped = VisionClipJson {
                    response: resp,
                    meta,
                };
                println!("{}", serde_json::to_string_pretty(&wrapped)?);
                return Ok(());
            }

            print!("{}", format_clip_response(&resp, &meta));
        }

        VisionCommand::Frame { url, out } => {
            let client = JavinfoClient::public_from_config()?;
            info!(url, "GET /vision/frame");
            let (bytes, timestamp_s) = client.vision_frame(&url).await?;
            write_atomic(&out, &bytes).await?;

            if args.json {
                let wrapped = VisionFrameJson {
                    path: out.display().to_string(),
                    bytes: bytes.len(),
                    timestamp_s,
                };
                println!("{}", serde_json::to_string_pretty(&wrapped)?);
                return Ok(());
            }

            print!("{}", format_frame_saved(&out, bytes.len(), timestamp_s));
        }

        VisionCommand::Feedback {
            request_id,
            verdict,
            mode,
            predicted,
            expected,
            note,
        } => {
            let request_id = request_id.trim();
            if request_id.is_empty() {
                bail!("request_id cannot be empty");
            }
            let client = JavinfoClient::from_config()?;
            let req = VisionFeedbackRequest {
                request_id: request_id.to_string(),
                mode: mode.map(|m| m.as_str().to_string()),
                verdict: verdict.as_str().to_string(),
                predicted_match: non_empty_owned(predicted),
                expected_code: non_empty_owned(expected),
                note: non_empty_owned(note),
            };
            info!(request_id, verdict = verdict.as_str(), "POST /vision/feedback");
            let resp = client.vision_feedback(&req).await?;

            if args.json {
                println!("{}", serde_json::to_string_pretty(&resp)?);
                return Ok(());
            }

            print!("{}", format_feedback(&resp));
        }
    }

    Ok(())
}

fn non_empty_owned(opt: Option<String>) -> Option<String> {
    opt.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

const MAX_FRAME_CODE_CHARS: usize = 64;
const MAX_FRAME_TIMESTAMP_S: f64 = 86_400.0;

/// Build a safe frame filename `<safe_code>_<idx>_<ts>s.webp` guaranteed not to escape its directory.
fn frame_filename(code: &str, idx: usize, timestamp_s: f64) -> String {
    let safe_code: String = sanitize_code(code)
        .replace("..", "_")
        .chars()
        .take(MAX_FRAME_CODE_CHARS)
        .collect();
    let safe_code = if safe_code.is_empty() {
        "video".to_string()
    } else {
        safe_code
    };
    let ts_clean = if timestamp_s.is_finite() && timestamp_s >= 0.0 {
        timestamp_s.min(MAX_FRAME_TIMESTAMP_S)
    } else {
        0.0
    };
    let ts_str = format!("{ts_clean:.2}");
    let ts_str = ts_str.trim_end_matches('0').trim_end_matches('.');
    let ts_str = if ts_str.is_empty() { "0" } else { ts_str };
    format!("{safe_code}_{idx}_{ts_str}s.webp")
}

async fn download_matched_frames(
    dir: &Path,
    resp: &VisionImageResponse,
) -> Result<Vec<Option<PathBuf>>> {
    tokio::fs::create_dir_all(dir).await?;
    let public = JavinfoClient::public_from_config()?;
    let code = resp
        .matched_code
        .as_deref()
        .or_else(|| resp.movie.as_ref().map(|m| m.code.as_str()))
        .unwrap_or("video");

    let mut saved = Vec::with_capacity(resp.matched_frames.len());
    for (idx, frame) in resp.matched_frames.iter().enumerate() {
        let Some(url) = frame
            .thumb_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            saved.push(None);
            continue;
        };

        let dest = dir.join(frame_filename(code, idx, frame.timestamp_s));
        match public.vision_frame_same_origin(url).await {
            Ok((bytes, _)) => match write_atomic(&dest, &bytes).await {
                Ok(()) => saved.push(Some(dest)),
                Err(e) => {
                    warn!("could not write frame {}: {e}", dest.display());
                    saved.push(None);
                }
            },
            Err(e) => {
                warn!("could not fetch frame {url}: {e}");
                saved.push(None);
            }
        }
    }
    Ok(saved)
}

fn format_image_response(
    resp: &VisionImageResponse,
    meta: &VisionCallMeta,
    saved_frames: &[Option<PathBuf>],
) -> String {
    let mut out = String::new();
    append_match_header(&mut out, resp.matched_code.as_deref(), resp.confidence, resp.timestamp_s);
    if let Some(movie) = &resp.movie {
        append_movie(&mut out, movie);
    }
    if !resp.matched_frames.is_empty() {
        let _ = writeln!(out, "frames");
        for (idx, frame) in resp.matched_frames.iter().enumerate() {
            let thumb = frame.thumb_url.as_deref().unwrap_or("-");
            let _ = writeln!(
                out,
                "  [{idx}] t={:.1}s  score={:.3}  {thumb}",
                frame.timestamp_s, frame.score
            );
            if let Some(Some(path)) = saved_frames.get(idx) {
                let _ = writeln!(out, "       saved {}", path.display());
            }
        }
    }
    if !resp.candidates.is_empty() {
        let _ = writeln!(out, "candidates");
        for c in &resp.candidates {
            let _ = writeln!(out, "  {:<16}  score={:.3}", c.code, c.score);
        }
    }
    append_meta(&mut out, meta);
    out
}

fn format_clip_response(resp: &VisionClipResponse, meta: &VisionCallMeta) -> String {
    let mut out = String::new();
    append_match_header(&mut out, resp.matched_code.as_deref(), resp.confidence, resp.timestamp_s);
    if let Some(movie) = &resp.movie {
        append_movie(&mut out, movie);
    }
    if !resp.candidates.is_empty() {
        let _ = writeln!(out, "candidates");
        for c in &resp.candidates {
            let _ = writeln!(out, "  {:<16}  score={:.3}", c.code, c.score);
        }
    }
    append_meta(&mut out, meta);
    out
}

fn append_match_header(
    out: &mut String,
    matched_code: Option<&str>,
    confidence: Option<f64>,
    timestamp_s: Option<f64>,
) {
    match matched_code.map(str::trim).filter(|s| !s.is_empty()) {
        Some(code) => {
            let _ = write!(out, "match    {code}");
            if let Some(conf) = confidence {
                let _ = write!(out, "  confidence={conf:.3}");
            }
            if let Some(ts) = timestamp_s {
                let _ = write!(out, "  t={ts:.1}s");
            }
            let _ = writeln!(out);
        }
        None => {
            let _ = writeln!(out, "no match");
        }
    }
}

fn append_movie(out: &mut String, m: &VisionMovie) {
    let _ = writeln!(out, "code     {}", m.code);
    if let Some(title) = m
        .title
        .as_deref()
        .filter(|s| !s.is_empty())
        .or(m.title_ja.as_deref().filter(|s| !s.is_empty()))
    {
        let _ = writeln!(out, "title    {title}");
    }
    if let Some(rd) = m.release_date.as_deref().filter(|s| !s.is_empty()) {
        let _ = writeln!(out, "release  {rd}");
    }
    if let Some(rt) = m.runtime_mins {
        let _ = writeln!(out, "runtime  {rt:.0} min");
    }
    if let Some(maker) = m.maker.as_deref().filter(|s| !s.is_empty()) {
        let _ = writeln!(out, "maker    {maker}");
    }
    if !m.actresses.is_empty() {
        let _ = writeln!(out, "cast     {}", m.actresses.join(", "));
    }
    if let Some(rating) = m.rating {
        let _ = writeln!(out, "rating   {rating:.2}");
    }
}

fn append_meta(out: &mut String, meta: &VisionCallMeta) {
    if let Some(req_id) = meta.request_id.as_deref().filter(|s| !s.is_empty()) {
        let _ = writeln!(out, "request  {req_id}");
    }
    if let (Some(rem), Some(limit)) = (meta.promo_remaining, meta.promo_limit) {
        if let Some(reset) = meta.promo_reset.as_deref().filter(|s| !s.is_empty()) {
            let _ = writeln!(out, "promo    {rem}/{limit} remaining (resets {reset})");
        } else {
            let _ = writeln!(out, "promo    {rem}/{limit} remaining");
        }
    }
}

fn format_frame_saved(path: &Path, bytes: usize, timestamp_s: Option<f64>) -> String {
    let mut out = format!("saved   {} ({bytes} bytes)", path.display());
    if let Some(ts) = timestamp_s {
        let _ = write!(out, "  t={ts:.1}s");
    }
    out.push('\n');
    out
}

fn format_feedback(resp: &VisionFeedbackResponse) -> String {
    let status = if resp.ok { "ok" } else { "error" };
    let mut out = format!(
        "{status}  id={}  request={}  verdict={}",
        resp.id, resp.request_id, resp.verdict
    );
    if let Some(expected) = resp.expected_code.as_deref().filter(|s| !s.is_empty()) {
        let _ = write!(out, "  expected={expected}");
    }
    out.push('\n');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{VisionClipCandidate, VisionImageCandidate, VisionMatchedFrame};
    use clap::Parser;
    use std::path::Component;

    #[derive(Debug, Parser)]
    struct TestCli {
        #[command(flatten)]
        args: VisionArgs,
    }

    #[test]
    fn sanitizes_frame_filenames_against_traversal() {
        let cases = [
            ("../../etc/passwd", 0, 12.5),
            ("foo/bar\\baz", 1, 0.0),
            ("..", 2, 3.25),
            ("a..b/c", 3, -5.0),
            ("ssis-001", 4, f64::NAN),
        ];
        for (code, idx, ts) in cases {
            let name = frame_filename(code, idx, ts);
            assert!(!name.contains('/'), "slash in {name}");
            assert!(!name.contains('\\'), "backslash in {name}");
            assert!(!name.contains(".."), "dotdot in {name}");
            let mut comps = Path::new(&name).components();
            assert!(matches!(comps.next(), Some(Component::Normal(_))));
            assert!(comps.next().is_none(), "multiple components in {name}");
            assert!(name.ends_with(".webp"));
        }
        assert_eq!(frame_filename("ssis-001", 0, 12.0), "SSIS-001_0_12s.webp");
        assert_eq!(frame_filename("ssis-001", 1, 12.5), "SSIS-001_1_12.5s.webp");

        let huge_code = "A".repeat(400);
        let name_huge = frame_filename(&huge_code, 9, 1e300);
        assert!(name_huge.len() <= 255, "name too long: {}", name_huge.len());
        assert_eq!(name_huge, format!("{}_9_86400s.webp", "A".repeat(64)));
        assert_eq!(frame_filename("SSIS-001", 0, f64::INFINITY), "SSIS-001_0_0s.webp");
        assert_eq!(frame_filename("SSIS-001", 0, f64::NEG_INFINITY), "SSIS-001_0_0s.webp");
        assert_eq!(frame_filename("SSIS-001", 0, f64::NAN), "SSIS-001_0_0s.webp");
    }

    #[test]
    fn parses_all_vision_subcommands() {
        let img = TestCli::try_parse_from([
            "t",
            "--json",
            "image",
            "shot.jpg",
            "--save-frames",
            "frames",
        ])
        .unwrap();
        assert!(img.args.json);
        match img.args.command {
            VisionCommand::Image { file, save_frames } => {
                assert_eq!(file, PathBuf::from("shot.jpg"));
                assert_eq!(save_frames, Some(PathBuf::from("frames")));
            }
            _ => panic!("expected image"),
        }

        let clip = TestCli::try_parse_from(["t", "clip", "sample.mp4"]).unwrap();
        assert!(matches!(clip.args.command, VisionCommand::Clip { .. }));

        let frame = TestCli::try_parse_from([
            "t",
            "frame",
            "/vision/frame/sig/exp/SSIS-001/0.webp",
            "out.webp",
        ])
        .unwrap();
        match frame.args.command {
            VisionCommand::Frame { url, out } => {
                assert_eq!(url, "/vision/frame/sig/exp/SSIS-001/0.webp");
                assert_eq!(out, PathBuf::from("out.webp"));
            }
            _ => panic!("expected frame"),
        }

        let fb = TestCli::try_parse_from([
            "t",
            "feedback",
            "req-123",
            "wrong",
            "--mode",
            "image",
            "--predicted",
            "AAA-001",
            "--expected",
            "BBB-002",
            "--note",
            "wrong scene",
        ])
        .unwrap();
        match fb.args.command {
            VisionCommand::Feedback {
                request_id,
                verdict,
                mode,
                predicted,
                expected,
                note,
            } => {
                assert_eq!(request_id, "req-123");
                assert_eq!(verdict, VisionVerdict::Wrong);
                assert_eq!(mode, Some(VisionMode::Image));
                assert_eq!(predicted.as_deref(), Some("AAA-001"));
                assert_eq!(expected.as_deref(), Some("BBB-002"));
                assert_eq!(note.as_deref(), Some("wrong scene"));
            }
            _ => panic!("expected feedback"),
        }
    }

    #[test]
    fn formats_vision_outputs() {
        let meta = VisionCallMeta {
            request_id: Some("req-abc".into()),
            promo_remaining: Some(7),
            promo_limit: Some(10),
            promo_reset: Some("2026-12-21T00:00:00Z".into()),
            ..Default::default()
        };
        let img = VisionImageResponse {
            matched_code: Some("SSIS-001".into()),
            confidence: Some(0.942),
            timestamp_s: Some(123.4),
            movie: Some(VisionMovie {
                code: "SSIS-001".into(),
                title: Some("Sample Title".into()),
                release_date: Some("2021-07-06".into()),
                runtime_mins: Some(120.0),
                maker: Some("S1".into()),
                actresses: vec!["Alice".into()],
                rating: Some(4.6),
                ..Default::default()
            }),
            matched_frames: vec![VisionMatchedFrame {
                timestamp_s: 123.4,
                score: 0.91,
                thumb_url: Some("/vision/frame/s/e/SSIS-001/0.webp".into()),
            }],
            candidates: vec![VisionImageCandidate {
                code: "SSIS-001".into(),
                score: 0.942,
                matched_frames: vec![],
            }],
        };
        let saved = vec![Some(PathBuf::from("frames/SSIS-001_0_123.4s.webp"))];
        let out = format_image_response(&img, &meta, &saved);
        assert!(out.contains("match    SSIS-001"));
        assert!(out.contains("saved frames/SSIS-001_0_123.4s.webp"));
        assert!(out.contains("request  req-abc"));
        assert!(out.contains("promo    7/10 remaining (resets 2026-12-21T00:00:00Z)"));

        let no_match = VisionClipResponse {
            matched_code: None,
            candidates: vec![VisionClipCandidate {
                code: "ABP-001".into(),
                score: 0.4,
            }],
            ..Default::default()
        };
        let clip_out = format_clip_response(&no_match, &VisionCallMeta::default());
        assert!(clip_out.contains("no match"));
        assert!(clip_out.contains("ABP-001"));

        let frame_out = format_frame_saved(Path::new("f.webp"), 2048, Some(5.5));
        assert_eq!(frame_out, "saved   f.webp (2048 bytes)  t=5.5s\n");

        let fb_out = format_feedback(&VisionFeedbackResponse {
            ok: true,
            id: "fb-1".into(),
            request_id: "req-abc".into(),
            verdict: "wrong".into(),
            expected_code: Some("BBB-002".into()),
        });
        assert_eq!(
            fb_out,
            "ok  id=fb-1  request=req-abc  verdict=wrong  expected=BBB-002\n"
        );
    }
}
