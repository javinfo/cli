use std::fmt::Write;

use color_eyre::eyre::{bail, Result};
use tracing::info;

use crate::api::{JavinfoClient, MovieResponse};
use crate::cli::MovieArgs;

pub async fn run(args: MovieArgs) -> Result<()> {
    let code = args.code.trim();
    if code.is_empty() {
        bail!("no DVD code given — example: `javinfo movie SSIS-001`");
    }

    let providers = args
        .providers
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let client = JavinfoClient::from_config()?;
    info!(code, ?providers, "POST /movie");

    let resp = client.movie(code, providers).await?;

    if args.json {
        println!("{}", serde_json::to_string_pretty(&resp)?);
        return Ok(());
    }

    print!("{}", format_movie(&resp, code));
    Ok(())
}

fn format_movie(resp: &MovieResponse, fallback_code: &str) -> String {
    let mut out = String::new();
    let source = resp.source.as_deref().unwrap_or("?");
    let result = resp.result.as_ref();
    let dvd = result
        .and_then(|r| r.dvd_id.as_deref())
        .unwrap_or(fallback_code);
    let title = result
        .and_then(|r| r.title_en.as_deref().or(r.title_ja.as_deref()))
        .unwrap_or("");

    if title.is_empty() {
        let _ = writeln!(out, "{dvd}  source={source}");
    } else {
        let _ = writeln!(out, "{dvd}  source={source}  {title}");
    }

    let extra = result.and_then(|r| r.extra.as_ref());

    // Streams only appear when a provider that has HLS answered (typically missav).
    if let Some(s) = extra
        .and_then(|e| e.streams.as_ref())
        .filter(|s| !s.master.is_empty())
    {
        let _ = writeln!(out, "master   {}", s.master);
        for v in &s.variants {
            let _ = writeln!(out, "variant  {v}");
        }
    }

    if let Some(e) = extra {
        if let Some(rating) = e.rating {
            let _ = writeln!(out, "rating   {rating:.2}/10");
        }
        if let Some(score) = e.score {
            match e.vote_count.filter(|v| v.is_finite() && *v > 0.0) {
                Some(votes) => {
                    let _ = writeln!(out, "score    {score:.2}/5 ({} votes)", format_num(votes));
                }
                None => {
                    let _ = writeln!(out, "score    {score:.2}/5");
                }
            }
        }
        if let Some(price) = e.price_jpy {
            let _ = writeln!(out, "price    ¥{}", format_num(price));
        }
        if let Some(sale) = non_empty(e.sale_status.as_deref()) {
            let _ = writeln!(out, "sale     {sale}");
        }
        if let Some(mosaic) = non_empty(e.mosaic.as_deref()) {
            let _ = writeln!(out, "mosaic   {mosaic}");
        }
        if let Some(fc2_url) = non_empty(e.fc2_url.as_deref()) {
            let _ = writeln!(out, "fc2      {fc2_url}");
        }
        if !e.download_links.is_empty() {
            let n = e.download_links.len();
            let hd = e
                .download_links
                .iter()
                .filter(|l| l.hd == Some(true))
                .count();
            let cnsub = e
                .download_links
                .iter()
                .filter(|l| l.cnsub == Some(true))
                .count();
            let noun = if n == 1 { "download" } else { "downloads" };
            let mut tags = Vec::new();
            if hd > 0 {
                tags.push(format!("{hd} HD"));
            }
            if cnsub > 0 {
                tags.push(format!("{cnsub} cnsub"));
            }
            if tags.is_empty() {
                let _ = writeln!(out, "links    {n} {noun}");
            } else {
                let _ = writeln!(out, "links    {n} {noun} ({})", tags.join(", "));
            }
        }
    }

    out
}

fn non_empty(s: Option<&str>) -> Option<&str> {
    s.map(str::trim).filter(|s| !s.is_empty())
}

fn format_num(v: f64) -> String {
    if v.fract() == 0.0 {
        format!("{v:.0}")
    } else {
        format!("{v}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{DownloadLink, MovieExtra, MovieResponse, MovieResult, Streams};

    #[test]
    fn formats_missav_with_streams_unchanged() {
        let resp = MovieResponse {
            q: "EBOD-391".into(),
            source: Some("missav".into()),
            result: Some(MovieResult {
                dvd_id: Some("EBOD-391".into()),
                title_en: Some("Sample".into()),
                extra: Some(MovieExtra {
                    streams: Some(Streams {
                        master: "https://surrit.com/abc/playlist.m3u8".into(),
                        variants: vec!["https://surrit.com/abc/720p/video.m3u8".into()],
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            }),
        };

        let out = format_movie(&resp, "EBOD-391");
        assert_eq!(
            out,
            "EBOD-391  source=missav  Sample\n\
             master   https://surrit.com/abc/playlist.m3u8\n\
             variant  https://surrit.com/abc/720p/video.m3u8\n"
        );
    }

    #[test]
    fn formats_rating_and_score_with_and_without_votes() {
        let javlib = MovieResponse {
            q: "SSIS-001".into(),
            source: Some("javlibrary".into()),
            result: Some(MovieResult {
                dvd_id: Some("SSIS-001".into()),
                title_en: Some("Title".into()),
                extra: Some(MovieExtra {
                    rating: Some(8.4),
                    ..Default::default()
                }),
                ..Default::default()
            }),
        };
        let out = format_movie(&javlib, "SSIS-001");
        assert!(out.contains("rating   8.40/10\n"), "{out}");

        let javdb = MovieResponse {
            q: "SSIS-001".into(),
            source: Some("javdb".into()),
            result: Some(MovieResult {
                dvd_id: Some("SSIS-001".into()),
                extra: Some(MovieExtra {
                    score: Some(4.25),
                    vote_count: Some(123.0),
                    ..Default::default()
                }),
                ..Default::default()
            }),
        };
        let out = format_movie(&javdb, "SSIS-001");
        assert!(out.contains("score    4.25/5 (123 votes)\n"), "{out}");

        let dti = MovieResponse {
            q: "070321_001".into(),
            source: Some("dti".into()),
            result: Some(MovieResult {
                dvd_id: Some("070321_001".into()),
                extra: Some(MovieExtra {
                    score: Some(4.2),
                    vote_count: Some(0.0),
                    ..Default::default()
                }),
                ..Default::default()
            }),
        };
        let out = format_movie(&dti, "070321_001");
        assert!(out.contains("score    4.20/5\n"), "{out}");
    }

    #[test]
    fn formats_javarch_and_download_links() {
        let resp = MovieResponse {
            q: "FC2-PPV-1234567".into(),
            source: Some("javarch".into()),
            result: Some(MovieResult {
                dvd_id: Some("FC2-PPV-1234567".into()),
                title_ja: Some("個人撮影".into()),
                extra: Some(MovieExtra {
                    price_jpy: Some(1980.0),
                    sale_status: Some("on_sale".into()),
                    mosaic: Some("unknown".into()),
                    fc2_url: Some("https://adult.contents.fc2.com/article/1234567/".into()),
                    download_links: vec![
                        DownloadLink {
                            hd: Some(true),
                            cnsub: Some(true),
                            ..Default::default()
                        },
                        DownloadLink {
                            hd: Some(true),
                            cnsub: Some(false),
                            ..Default::default()
                        },
                    ],
                    ..Default::default()
                }),
                ..Default::default()
            }),
        };

        let out = format_movie(&resp, "FC2-PPV-1234567");
        assert!(out.contains("price    ¥1980\n"), "{out}");
        assert!(out.contains("sale     on_sale\n"), "{out}");
        assert!(out.contains("mosaic   unknown\n"), "{out}");
        assert!(
            out.contains("fc2      https://adult.contents.fc2.com/article/1234567/\n"),
            "{out}"
        );
        assert!(out.contains("links    2 downloads (2 HD, 1 cnsub)\n"), "{out}");

        let only_plain = MovieResponse {
            q: "ABP-123".into(),
            source: Some("javbus".into()),
            result: Some(MovieResult {
                dvd_id: Some("ABP-123".into()),
                extra: Some(MovieExtra {
                    download_links: vec![DownloadLink::default()],
                    ..Default::default()
                }),
                ..Default::default()
            }),
        };
        let out = format_movie(&only_plain, "ABP-123");
        assert!(out.contains("links    1 download\n"), "{out}");
    }
}
