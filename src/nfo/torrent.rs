//! Torrent / magnet sidecars for `--write torrent`.

use crate::api::MovieExtra;

use super::layout::Layout;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TorrentJob {
    pub dest: std::path::PathBuf,
    pub kind: TorrentKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TorrentKind {
    Download(String),
    Magnet(String),
}

pub fn jobs(layout: &Layout, extra: &MovieExtra) -> Vec<TorrentJob> {
    let mut out = Vec::new();
    for (i, link) in extra.download_links.iter().enumerate() {
        let name = safe_name(
            link.name
                .as_deref()
                .or(link.hash.as_deref())
                .unwrap_or(""),
            i + 1,
        );
        if let Some(url) = link.url.as_deref().filter(|u| looks_like_torrent_url(u)) {
            out.push(TorrentJob {
                dest: layout.torrent_file(&name, true),
                kind: TorrentKind::Download(url.to_string()),
            });
        } else if let Some(m) = nonempty(link.magnet.as_deref()) {
            out.push(TorrentJob {
                dest: layout.torrent_file(&name, false),
                kind: TorrentKind::Magnet(format!("{m}\n")),
            });
        }
    }
    for (i, t) in extra.torrents.iter().enumerate() {
        let name = safe_name(t.download_id.as_deref().unwrap_or(""), extra.download_links.len() + i + 1);
        if let Some(url) = t.url.as_deref().filter(|u| looks_like_torrent_url(u)) {
            out.push(TorrentJob {
                dest: layout.torrent_file(&name, true),
                kind: TorrentKind::Download(url.to_string()),
            });
        } else if let Some(m) = nonempty(t.magnet_uri.as_deref()) {
            out.push(TorrentJob {
                dest: layout.torrent_file(&name, false),
                kind: TorrentKind::Magnet(format!("{m}\n")),
            });
        }
    }
    out
}

pub fn looks_like_torrent_url(url: &str) -> bool {
    let u = url.to_ascii_lowercase();
    u.contains(".torrent")
}

fn safe_name(raw: &str, fallback: usize) -> String {
    let s: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let s = s.trim_matches('-').to_string();
    if s.is_empty() {
        fallback.to_string()
    } else {
        s.chars().take(40).collect()
    }
}

fn nonempty(s: Option<&str>) -> Option<&str> {
    s.map(str::trim).filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::DownloadLink;
    use crate::nfo::code::ParsedCode;
    use crate::nfo::layout::{plan, WriteMode};
    use std::path::PathBuf;

    #[test]
    fn url_becomes_torrent_magnet_becomes_magnet() {
        let root = PathBuf::from("/lib");
        let video = root.join("SSIS-001.mp4");
        let layout = plan(
            &video,
            &root,
            &ParsedCode {
                code: "SSIS-001".into(),
                part: None,
            },
            "SSIS-001",
            WriteMode::Torrent,
        );
        let extra = MovieExtra {
            download_links: vec![
                DownloadLink {
                    name: Some("sukebei".into()),
                    url: Some("https://example.test/a.torrent".into()),
                    magnet: Some("magnet:?xt=urn:btih:aaa".into()),
                    ..Default::default()
                },
                DownloadLink {
                    name: Some("nyaa".into()),
                    magnet: Some("magnet:?xt=urn:btih:bbb".into()),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let j = jobs(&layout, &extra);
        assert_eq!(j.len(), 2);
        assert!(matches!(j[0].kind, TorrentKind::Download(_)));
        assert!(j[0].dest.to_string_lossy().ends_with(".torrent"));
        assert!(matches!(j[1].kind, TorrentKind::Magnet(_)));
        assert!(j[1].dest.to_string_lossy().ends_with(".magnet"));
        assert!(!j.iter().any(|x| {
            matches!(&x.kind, TorrentKind::Magnet(body) if body.starts_with("d8:"))
        }));
    }
}
