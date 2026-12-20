//! `/resolve` and `/resolve/*` commands.

use std::fmt::Write as _;
use std::io::{self, Read as _};
use std::path::PathBuf;

use clap::{Args, Subcommand, ValueEnum};
use color_eyre::eyre::{bail, Context, Result};
use serde_json::Value;
use tracing::info;

use crate::api::{
    JavinfoClient, ResolveBatchResponse, ResolveCompareResponse, ResolveProvenanceResponse,
    ResolveResponse, ResolveStreamsResponse,
};
use crate::nfo::art::write_atomic;

const MAX_BATCH_CODES: usize = 100;

#[derive(Debug, Args)]
pub struct ResolveArgs {
    /// Output raw JSON response.
    #[arg(long, global = true)]
    pub json: bool,

    #[command(subcommand)]
    pub command: ResolveCommand,
}

#[derive(Debug, Subcommand)]
pub enum ResolveCommand {
    /// Resolve a code and optionally save its rendered share card (`GET /resolve`).
    #[command(visible_alias = "lookup")]
    Card {
        /// DVD / product code or content ID.
        q: String,

        /// Share card image format.
        #[arg(short = 'f', long, value_enum, default_value_t = CardFormat::Png)]
        format: CardFormat,

        /// Decode the share card data URI and write image bytes to this path.
        #[arg(short = 'o', long = "out", value_name = "PATH")]
        out: Option<PathBuf>,
    },

    /// Resolve up to 100 codes in one batch request (`POST /resolve/batch`).
    Batch {
        /// Codes to resolve (combined with `--file` if provided).
        codes: Vec<String>,

        /// Read newline-separated codes from a file, or `-` for stdin.
        #[arg(short = 'f', long, value_name = "PATH")]
        file: Option<PathBuf>,
    },

    /// Compare two codes for shared metadata and similarity (`GET /resolve/compare`).
    Compare {
        /// First DVD / product code.
        a: String,
        /// Second DVD / product code.
        b: String,
    },

    /// Show per-field source provenance and confidence (`GET /resolve/provenance`).
    Provenance {
        /// DVD / product code.
        q: String,
    },

    /// Show playback availability and stream URLs (`GET /resolve/streams`).
    Streams {
        /// DVD / product code.
        q: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CardFormat {
    Png,
    Jpg,
    Svg,
}

impl CardFormat {
    fn as_str(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpg => "jpg",
            Self::Svg => "svg",
        }
    }
}

pub async fn run(args: ResolveArgs) -> Result<()> {
    let client = JavinfoClient::from_config()?;

    match args.command {
        ResolveCommand::Card { q, format, out } => {
            let q = require_non_empty(&q, "code")?;
            info!(q, format = format.as_str(), "GET /resolve");
            let resp = client.resolve(q, Some(format.as_str())).await?;

            let mut saved: Option<(PathBuf, usize)> = None;
            if let Some(out_path) = out {
                let card = resp
                    .card
                    .as_ref()
                    .filter(|c| !c.data_uri.trim().is_empty())
                    .ok_or_else(|| {
                        color_eyre::eyre::eyre!("response did not include a share card data URI")
                    })?;
                let bytes = decode_data_uri(&card.data_uri)?;
                write_atomic(&out_path, &bytes).await?;
                saved = Some((out_path, bytes.len()));
            }

            if args.json {
                println!("{}", serde_json::to_string_pretty(&resp)?);
                return Ok(());
            }

            print!("{}", format_card(&resp, saved.as_ref()));
        }

        ResolveCommand::Batch { codes, file } => {
            let file_content = match file {
                Some(path) => Some(read_batch_input(&path).await?),
                None => None,
            };
            let batch_codes = collect_batch_codes(&codes, file_content.as_deref())?;
            info!(count = batch_codes.len(), "POST /resolve/batch");
            let resp = client.resolve_batch(&batch_codes).await?;

            if args.json {
                println!("{}", serde_json::to_string_pretty(&resp)?);
                return Ok(());
            }

            print!("{}", format_batch(&resp));
        }

        ResolveCommand::Compare { a, b } => {
            let a = require_non_empty(&a, "first code")?;
            let b = require_non_empty(&b, "second code")?;
            info!(a, b, "GET /resolve/compare");
            let resp = client.resolve_compare(a, b).await?;

            if args.json {
                println!("{}", serde_json::to_string_pretty(&resp)?);
                return Ok(());
            }

            print!("{}", format_compare(&resp));
        }

        ResolveCommand::Provenance { q } => {
            let q = require_non_empty(&q, "code")?;
            info!(q, "GET /resolve/provenance");
            let resp = client.resolve_provenance(q).await?;

            if args.json {
                println!("{}", serde_json::to_string_pretty(&resp)?);
                return Ok(());
            }

            print!("{}", format_provenance(&resp));
        }

        ResolveCommand::Streams { q } => {
            let q = require_non_empty(&q, "code")?;
            info!(q, "GET /resolve/streams");
            let resp = client.resolve_streams(q).await?;

            if args.json {
                println!("{}", serde_json::to_string_pretty(&resp)?);
                return Ok(());
            }

            print!("{}", format_streams(&resp));
        }
    }

    Ok(())
}

fn require_non_empty<'a>(raw: &'a str, label: &str) -> Result<&'a str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("{label} cannot be empty");
    }
    Ok(trimmed)
}

async fn read_batch_input(path: &PathBuf) -> Result<String> {
    if path.as_os_str() == "-" {
        let mut buf = String::new();
        io::stdin()
            .read_to_string(&mut buf)
            .wrap_err("could not read codes from stdin")?;
        return Ok(buf);
    }
    tokio::fs::read_to_string(path)
        .await
        .wrap_err_with(|| format!("could not read {}", path.display()))
}

fn parse_batch_lines(content: &str) -> Vec<String> {
    content
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(str::to_string)
        .collect()
}

fn collect_batch_codes(positional: &[String], file_content: Option<&str>) -> Result<Vec<String>> {
    let mut codes: Vec<String> = positional
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    if let Some(content) = file_content {
        codes.extend(parse_batch_lines(content));
    }
    if codes.is_empty() {
        bail!("no codes provided — pass positional codes or `--file <path|->`");
    }
    if codes.len() > MAX_BATCH_CODES {
        bail!(
            "too many codes ({} given, maximum is {MAX_BATCH_CODES})",
            codes.len()
        );
    }
    Ok(codes)
}

/// Decode a `data:` URI (base64 or URL-encoded/plain text payload).
pub(crate) fn decode_data_uri(uri: &str) -> Result<Vec<u8>> {
    let trimmed = uri.trim();
    if !trimmed
        .get(..5)
        .is_some_and(|p| p.eq_ignore_ascii_case("data:"))
    {
        bail!("invalid data URI: expected `data:` prefix");
    }
    let rest = trimmed
        .get(5..)
        .ok_or_else(|| color_eyre::eyre::eyre!("invalid data URI: expected `data:` prefix"))?;
    let Some((meta, payload)) = rest.split_once(',') else {
        bail!("invalid data URI: missing `,` separator");
    };
    let is_base64 = meta
        .split(';')
        .any(|part| part.trim().eq_ignore_ascii_case("base64"));
    if is_base64 {
        decode_base64(payload)
    } else {
        Ok(percent_decode(payload))
    }
}

/// Standard RFC 4648 base64 decoder supporting ASCII whitespace and optional padding.
fn decode_base64(input: &str) -> Result<Vec<u8>> {
    let bytes: Vec<u8> = input
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    if bytes.is_empty() {
        return Ok(Vec::new());
    }

    let has_padding = bytes.contains(&b'=');
    if has_padding && !bytes.len().is_multiple_of(4) {
        bail!("invalid base64: padded input length must be a multiple of 4");
    }

    let first_pad = bytes.iter().position(|&b| b == b'=');
    let data_len = first_pad.unwrap_or(bytes.len());
    if let Some(pos) = first_pad {
        let pad_len = bytes.len() - pos;
        if pad_len > 2 || bytes[pos..].iter().any(|&b| b != b'=') {
            bail!("invalid base64: malformed padding");
        }
    }

    let rem = data_len % 4;
    if rem == 1 {
        bail!("invalid base64: truncated trailing quartet");
    }

    let mut out = Vec::with_capacity((data_len * 3) / 4);
    let mut i = 0;
    while i + 4 <= data_len {
        let a = b64_val(bytes[i])?;
        let b = b64_val(bytes[i + 1])?;
        let c = b64_val(bytes[i + 2])?;
        let d = b64_val(bytes[i + 3])?;
        out.push((a << 2) | (b >> 4));
        out.push((b << 4) | (c >> 2));
        out.push((c << 6) | d);
        i += 4;
    }

    match rem {
        0 => {}
        2 => {
            let a = b64_val(bytes[i])?;
            let b = b64_val(bytes[i + 1])?;
            out.push((a << 2) | (b >> 4));
        }
        3 => {
            let a = b64_val(bytes[i])?;
            let b = b64_val(bytes[i + 1])?;
            let c = b64_val(bytes[i + 2])?;
            out.push((a << 2) | (b >> 4));
            out.push((b << 4) | (c >> 2));
        }
        _ => unreachable!(),
    }

    Ok(out)
}

fn b64_val(b: u8) -> Result<u8> {
    match b {
        b'A'..=b'Z' => Ok(b - b'A'),
        b'a'..=b'z' => Ok(b - b'a' + 26),
        b'0'..=b'9' => Ok(b - b'0' + 52),
        b'+' => Ok(62),
        b'/' => Ok(63),
        _ => Err(color_eyre::eyre::eyre!("invalid base64 character: 0x{b:02x}")),
    }
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn percent_decode(input: &str) -> Vec<u8> {
    let raw = input.as_bytes();
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'%'
            && i + 2 < raw.len()
            && let (Some(hi), Some(lo)) = (hex_val(raw[i + 1]), hex_val(raw[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(raw[i]);
        i += 1;
    }
    out
}

fn format_card(resp: &ResolveResponse, saved: Option<&(PathBuf, usize)>) -> String {
    let mut out = String::new();
    let core = &resp.core;
    let status = if core.found { "found" } else { "miss" };
    let _ = writeln!(out, "code     {} ({status})", display_or_dash(&core.code));
    if !core.input.is_empty() && core.input != core.code {
        let _ = writeln!(out, "input    {}", core.input);
    }
    if !core.share_slug.is_empty() {
        let _ = writeln!(out, "slug     {}", core.share_slug);
    }
    if !core.link.is_empty() {
        let _ = writeln!(out, "link     {}", core.link);
    }
    if !core.sources.is_empty() {
        let _ = writeln!(out, "sources  {}", core.sources.join(", "));
    }
    if !core.variants.is_empty() {
        let _ = writeln!(out, "variants {}", core.variants.join(", "));
    }
    if let Some(cid) = core.content_id_guess.as_deref().filter(|s| !s.is_empty()) {
        let _ = writeln!(out, "content  {cid}");
    }
    if let Some(card) = &resp.card {
        let size = saved
            .map(|(_, len)| *len)
            .or_else(|| decode_data_uri(&card.data_uri).ok().map(|b| b.len()));
        let size_str = match size {
            Some(n) => format!("{n} bytes"),
            None => format!("{} chars", card.data_uri.len()),
        };
        let _ = writeln!(
            out,
            "card     {} ({}, {size_str})",
            display_or_dash(&card.format),
            display_or_dash(&card.mime)
        );
    }
    if let Some((path, bytes)) = saved {
        let _ = writeln!(out, "saved    {} ({bytes} bytes)", path.display());
    }
    out
}

fn format_batch(resp: &ResolveBatchResponse) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "resolved {}/{}", resp.found, resp.count);
    let input_w = resp
        .results
        .iter()
        .map(|r| r.input.len())
        .max()
        .unwrap_or(0)
        .min(32);
    let code_w = resp
        .results
        .iter()
        .map(|r| r.code.len())
        .max()
        .unwrap_or(0)
        .min(32);
    for item in &resp.results {
        let status = if item.found { "found" } else { "miss" };
        let _ = writeln!(
            out,
            "  {:<input_w$} -> {:<code_w$} ({status})",
            item.input,
            display_or_dash(&item.code)
        );
    }
    out
}

fn format_compare(resp: &ResolveCompareResponse) -> String {
    let mut out = String::new();
    let pct = if (0.0..=1.0).contains(&resp.similarity) {
        resp.similarity * 100.0
    } else {
        resp.similarity
    };
    let _ = writeln!(out, "similarity  {pct:.1}%");
    let _ = writeln!(
        out,
        "a           {}  [{}]",
        display_or_dash(&resp.a.code),
        join_or_dash(&resp.a.sources)
    );
    let _ = writeln!(
        out,
        "b           {}  [{}]",
        display_or_dash(&resp.b.code),
        join_or_dash(&resp.b.sources)
    );
    if let Some(maker) = resp.shared.maker.as_deref().filter(|s| !s.is_empty()) {
        let _ = writeln!(out, "maker       {maker}");
    }
    if !resp.shared.actresses.is_empty() {
        let _ = writeln!(out, "actresses   {}", resp.shared.actresses.join(", "));
    }
    if !resp.shared.categories.is_empty() {
        let _ = writeln!(out, "categories  {}", resp.shared.categories.join(", "));
    }
    out
}

fn format_provenance(resp: &ResolveProvenanceResponse) -> String {
    let mut out = String::new();
    let status = if resp.found { "found" } else { "miss" };
    let _ = writeln!(out, "code     {} ({status})", display_or_dash(&resp.code));
    if !resp.sources.is_empty() {
        let _ = writeln!(out, "sources  {}", resp.sources.join(", "));
    }
    if resp.fields.is_empty() {
        return out;
    }
    let key_w = resp
        .fields
        .keys()
        .map(String::len)
        .max()
        .unwrap_or(5)
        .clamp(5, 24);
    let src_w = resp
        .fields
        .values()
        .map(|f| f.source.len())
        .max()
        .unwrap_or(6)
        .clamp(6, 16);
    let _ = writeln!(
        out,
        "  {:<key_w$}  {:<src_w$}  {:>5}  {:>4}  value",
        "field", "source", "conf", "cand"
    );
    for (field, info) in &resp.fields {
        let _ = writeln!(
            out,
            "  {:<key_w$}  {:<src_w$}  {:>5.2}  {:>4}  {}",
            field,
            display_or_dash(&info.source),
            info.confidence,
            info.candidates.len(),
            compact_value(&info.value)
        );
    }
    out
}

fn format_streams(resp: &ResolveStreamsResponse) -> String {
    let mut out = String::new();
    let status = if resp.found { "found" } else { "miss" };
    let _ = writeln!(out, "code         {} ({status})", display_or_dash(&resp.code));
    let _ = writeln!(out, "playback     {}", display_or_dash(&resp.playback));
    let avail = &resp.availability;
    let subs = if avail.subtitles.is_empty() {
        "-".to_string()
    } else {
        avail.subtitles.join(",")
    };
    let _ = writeln!(
        out,
        "availability magnets={} stream={} sample={} trailer={} gallery={} subs={} uncensored={} score={:.2}",
        avail.magnets,
        avail.stream,
        avail.sample,
        avail.trailer,
        avail.gallery,
        subs,
        avail.uncensored,
        avail.score
    );
    if let Some(streams) = &resp.streams {
        if !streams.master.is_empty() {
            let _ = writeln!(out, "master       {}", streams.master);
        }
        for v in &streams.variants {
            let _ = writeln!(out, "variant      {v}");
        }
    }
    if let Some(sample) = resp.sample_url.as_deref().filter(|s| !s.is_empty()) {
        let _ = writeln!(out, "sample       {sample}");
    }
    if resp.gallery_count > 0 {
        let _ = writeln!(out, "gallery      {}", resp.gallery_count);
    }
    if !resp.sources.is_empty() {
        let _ = writeln!(out, "sources      {}", resp.sources.join(", "));
    }
    out
}

fn compact_value(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "-".to_string(),
        other => serde_json::to_string(other).unwrap_or_else(|_| "-".to_string()),
    }
}

fn display_or_dash(s: &str) -> &str {
    let t = s.trim();
    if t.is_empty() {
        "-"
    } else {
        t
    }
}

fn join_or_dash(items: &[String]) -> String {
    if items.is_empty() {
        "-".to_string()
    } else {
        items.join(", ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Debug, Parser)]
    struct TestCli {
        #[command(flatten)]
        args: ResolveArgs,
    }

    #[test]
    fn decodes_base64_data_uris_padded_unpadded_and_with_whitespace() {
        let png_bytes = b"\x89PNG\r\n\x1a\nhello";
        let uri_padded = "data:image/png;base64,iVBORw0KGgo=\n  aGVsbG8=";
        // Concatenate properly encoded single base64 string with embedded whitespace
        let uri_ws = "data:image/png;base64,iVBORw0K\n  GgpoZWxs bw==";
        let decoded = decode_data_uri(uri_ws).unwrap();
        assert_eq!(decoded, png_bytes);

        let jpg_unpadded = "data:image/jpeg;base64,/9j/2wBDAA";
        assert_eq!(
            decode_data_uri(jpg_unpadded).unwrap(),
            decode_data_uri("data:image/jpeg;base64,/9j/2wBDAA==").unwrap()
        );

        assert_eq!(decode_data_uri("data:text/plain;base64,TQ").unwrap(), b"M");
        assert_eq!(
            decode_data_uri("data:text/plain;base64,TQ==").unwrap(),
            b"M"
        );
        assert_eq!(
            decode_data_uri("data:text/plain;base64,TWE").unwrap(),
            b"Ma"
        );
        assert_eq!(
            decode_data_uri("data:text/plain;base64,TWE=").unwrap(),
            b"Ma"
        );
        assert_eq!(
            decode_data_uri("data:text/plain;base64,aGVsbG8=").unwrap(),
            b"hello"
        );
        assert_eq!(
            decode_data_uri("data:text/plain;base64,").unwrap(),
            b""
        );

        // Two concatenated padded blocks is invalid base64.
        assert!(decode_data_uri(uri_padded).is_err());
    }

    #[test]
    fn rejects_invalid_base64_and_malformed_data_uris() {
        assert!(decode_data_uri("https://example.com/a.png").is_err());
        assert!(decode_data_uri("data:image/png;base64").is_err());
        assert!(decode_data_uri("data:image/png;base64,abcde").is_err());
        assert!(decode_data_uri("data:image/png;base64,ab!d").is_err());
        assert!(decode_data_uri("data:image/png;base64,a=bc").is_err());
        assert!(decode_data_uri("data:image/png;base64,a===").is_err());
        assert!(decode_data_uri("data:image/png;base64,ab=").is_err());
        // Multibyte UTF-8 strings must return Err cleanly without slicing panics.
        assert!(decode_data_uri("日本語").is_err());
        assert!(decode_data_uri("データ:image/png;base64,aGVsbG8=").is_err());
    }

    #[test]
    fn decodes_svg_percent_encoded_and_plain() {
        let enc = "data:image/svg+xml;charset=utf-8,%3Csvg%20width%3D%22100%25%22%3E%3C%2Fsvg%3E";
        assert_eq!(
            String::from_utf8(decode_data_uri(enc).unwrap()).unwrap(),
            r#"<svg width="100%"></svg>"#
        );
        let plain = "data:image/svg+xml,<svg width=\"100%\"></svg>";
        assert_eq!(
            String::from_utf8(decode_data_uri(plain).unwrap()).unwrap(),
            r#"<svg width="100%"></svg>"#
        );
    }

    #[test]
    fn parses_and_validates_batch_codes() {
        let file = "\n# comment line\n  SSIS-001  \nEBOD-391\n   # indented\n";
        assert_eq!(
            parse_batch_lines(file),
            vec!["SSIS-001".to_string(), "EBOD-391".to_string()]
        );

        let combined = collect_batch_codes(&["ABP-123".into()], Some(file)).unwrap();
        assert_eq!(combined, vec!["ABP-123", "SSIS-001", "EBOD-391"]);

        assert!(collect_batch_codes(&[], Some("# only comments\n\n")).is_err());

        let too_many: Vec<String> = (0..101).map(|i| format!("CODE-{i}")).collect();
        assert!(collect_batch_codes(&too_many, None).is_err());
    }

    #[test]
    fn parses_resolve_cli_subcommands() {
        let c = TestCli::try_parse_from(["t", "--json", "lookup", "SSIS-001", "-f", "svg", "-o", "out.svg"]).unwrap();
        assert!(c.args.json);
        match c.args.command {
            ResolveCommand::Card { q, format, out } => {
                assert_eq!(q, "SSIS-001");
                assert_eq!(format, CardFormat::Svg);
                assert_eq!(out, Some(PathBuf::from("out.svg")));
            }
            _ => panic!("expected card"),
        }

        let b = TestCli::try_parse_from(["t", "batch", "A-1", "B-2", "--file", "-"]).unwrap();
        match b.args.command {
            ResolveCommand::Batch { codes, file } => {
                assert_eq!(codes, vec!["A-1", "B-2"]);
                assert_eq!(file, Some(PathBuf::from("-")));
            }
            _ => panic!("expected batch"),
        }

        let cmp = TestCli::try_parse_from(["t", "compare", "A-1", "B-2"]).unwrap();
        assert!(matches!(cmp.args.command, ResolveCommand::Compare { .. }));

        let prov = TestCli::try_parse_from(["t", "provenance", "A-1"]).unwrap();
        assert!(matches!(prov.args.command, ResolveCommand::Provenance { .. }));

        let st = TestCli::try_parse_from(["t", "streams", "A-1"]).unwrap();
        assert!(matches!(st.args.command, ResolveCommand::Streams { .. }));
    }
}
