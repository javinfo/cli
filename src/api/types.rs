//! Response types — permissive so provider shape drift does not break the CLI.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct MovieResponse {
    pub q: String,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub result: Option<MovieResult>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MovieResult {
    #[serde(default)]
    pub content_id: Option<String>,
    #[serde(default)]
    pub dvd_id: Option<String>,
    #[serde(default)]
    pub title_en: Option<String>,
    #[serde(default)]
    pub title_ja: Option<String>,
    #[serde(default)]
    pub comment_en: Option<String>,
    #[serde(default)]
    pub comment_ja: Option<String>,
    #[serde(default)]
    pub runtime_mins: Option<f64>,
    #[serde(default)]
    pub release_date: Option<String>,
    #[serde(default)]
    pub makers: Vec<String>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub series: Option<String>,
    #[serde(default)]
    pub categories: Vec<String>,
    #[serde(default)]
    pub actresses: Vec<String>,
    #[serde(default)]
    pub actors: Vec<String>,
    #[serde(default)]
    pub directors: Vec<String>,
    #[serde(default)]
    pub authors: Vec<String>,
    #[serde(default)]
    pub jacket_full_url: Option<String>,
    #[serde(default)]
    pub jacket_thumb_url: Option<String>,
    #[serde(default)]
    pub site: Option<String>,
    #[serde(default)]
    pub service_code: Option<String>,
    #[serde(default)]
    pub extra: Option<MovieExtra>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MovieExtra {
    #[serde(default)]
    pub actresses_rich: Vec<ActressRich>,
    #[serde(default)]
    pub sample_url: Option<String>,
    #[serde(default)]
    pub gallery_full: Vec<String>,
    #[serde(default)]
    pub gallery_thumb: Vec<String>,
    #[serde(default)]
    pub download_links: Vec<DownloadLink>,
    #[serde(default)]
    pub score: Option<f64>,
    #[serde(default)]
    pub vote_count: Option<f64>,
    #[serde(default)]
    pub page_url: Option<String>,
    #[serde(default)]
    pub streams: Option<Streams>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub sample_images: Vec<String>,
    #[serde(default)]
    pub trailer_url: Option<String>,
    #[serde(default)]
    pub torrents: Vec<TorrentLink>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct ActressRich {
    pub name: String,
    #[serde(default)]
    pub image: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadLink {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub hash: Option<String>,
    #[serde(default)]
    pub magnet: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub size: Option<f64>,
    #[serde(default)]
    pub hd: Option<bool>,
    #[serde(default)]
    pub files_count: Option<f64>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TorrentLink {
    #[serde(default)]
    pub magnet_uri: Option<String>,
    #[serde(default)]
    pub size: Option<String>,
    #[serde(default)]
    pub seeds: Option<f64>,
    #[serde(default)]
    pub leeches: Option<f64>,
    #[serde(default)]
    pub date: Option<String>,
    #[serde(default)]
    pub download_id: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Streams {
    pub master: String,
    #[serde(default)]
    pub variants: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileResponse {
    /// Remaining balance in micro-USD (`1_000_000` = `$1.00`).
    pub balance: i64,
    pub has_paid: bool,
    pub rpm: u32,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ApiErrorBody {
    #[serde(default)]
    #[allow(dead_code)]
    pub code: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_missav_movie_fixture() {
        let raw = r#"{
          "q": "EBOD-391",
          "source": "missav",
          "result": {
            "contentId": null,
            "dvdId": "EBOD-391",
            "titleEn": "Breast Milk",
            "jacketFullUrl": "https://fourhoi.com/ebod-391/cover-n.jpg",
            "site": "missav",
            "extra": {
              "pageUrl": "https://missav.ws/en/ebod-391",
              "streams": {
                "master": "https://surrit.com/abc/playlist.m3u8",
                "variants": [
                  "https://surrit.com/abc/1280x720/video.m3u8",
                  "https://surrit.com/abc/842x480/video.m3u8"
                ]
              }
            }
          }
        }"#;
        let resp: MovieResponse = serde_json::from_str(raw).unwrap();
        assert_eq!(resp.q, "EBOD-391");
        assert_eq!(resp.source.as_deref(), Some("missav"));
        let streams = resp.result.unwrap().extra.unwrap().streams.unwrap();
        assert!(streams.master.ends_with("playlist.m3u8"));
        assert_eq!(streams.variants.len(), 2);
    }

    #[test]
    fn parse_r18_rich_fixture() {
        let raw = r#"{
          "q": "SSIS-001",
          "source": "fanza",
          "result": {
            "contentId": "ssis001",
            "dvdId": "SSIS-001",
            "titleEn": "English title",
            "titleJa": "日本語",
            "commentEn": "A plot.",
            "runtimeMins": 120,
            "releaseDate": "2021-07-06T00:00:00.000Z",
            "makers": ["S1"],
            "label": "S1 NO.1 STYLE",
            "series": "A series",
            "categories": ["Solo"],
            "actresses": ["Ema Kisaki"],
            "directors": ["Someone"],
            "jacketFullUrl": "https://pics.dmm.co.jp/cover.jpg",
            "jacketThumbUrl": "https://pics.dmm.co.jp/thumb.jpg",
            "extra": {
              "actressesRich": [{"name": "Ema Kisaki", "image": "https://pics.dmm.co.jp/a.jpg"}],
              "sampleUrl": "https://cdn.javinfo.dev/v/cc3001.dmm.co.jp/sample.mp4",
              "trailerUrl": "https://cdn.javinfo.dev/v/cc3001.dmm.co.jp/trailer.mp4",
              "galleryFull": ["https://pics.dmm.co.jp/g1.jpg", "https://pics.dmm.co.jp/g2.jpg"]
            }
          }
        }"#;
        let resp: MovieResponse = serde_json::from_str(raw).unwrap();
        let r = resp.result.unwrap();
        assert_eq!(r.dvd_id.as_deref(), Some("SSIS-001"));
        assert_eq!(r.actresses, ["Ema Kisaki"]);
        assert_eq!(r.makers, ["S1"]);
        let extra = r.extra.unwrap();
        assert_eq!(extra.gallery_full.len(), 2);
        assert!(extra.trailer_url.unwrap().contains("trailer.mp4"));
        assert_eq!(extra.actresses_rich[0].name, "Ema Kisaki");
    }

    #[test]
    fn parse_javdb_download_links() {
        let raw = r#"{
          "q": "SSIS-001",
          "source": "javdb",
          "result": {
            "dvdId": "SSIS-001",
            "titleJa": "タイトル",
            "extra": {
              "downloadLinks": [
                {
                  "name": "sukebei",
                  "hash": "abc123",
                  "magnet": "magnet:?xt=urn:btih:abc123",
                  "url": "https://example.test/a.torrent"
                }
              ]
            }
          }
        }"#;
        let resp: MovieResponse = serde_json::from_str(raw).unwrap();
        let links = resp.result.unwrap().extra.unwrap().download_links;
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].name.as_deref(), Some("sukebei"));
        assert!(links[0].magnet.as_deref().unwrap().starts_with("magnet:"));
        assert!(links[0].url.as_deref().unwrap().ends_with(".torrent"));
    }

    #[test]
    fn parse_profile_fixture() {
        let raw = r#"{"balance":1099200,"hasPaid":true,"rpm":60}"#;
        let resp: ProfileResponse = serde_json::from_str(raw).unwrap();
        assert_eq!(resp.balance, 1_099_200);
        assert!(resp.has_paid);
        assert_eq!(resp.rpm, 60);
    }
}
