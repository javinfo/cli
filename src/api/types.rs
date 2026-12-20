//! Response types — permissive so provider shape drift does not break the CLI.

use serde::{Deserialize, Serialize};

/// All 10 movie/query providers in the API's default waterfall order.
#[allow(dead_code)]
pub const ALL_PROVIDERS: [&str; 10] = [
    "fanza",
    "dmm",
    "javdatabase",
    "sextb",
    "javlibrary",
    "javbus",
    "javdb",
    "missav",
    "dti",
    "javarch",
];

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
    #[serde(default)]
    pub rating: Option<f64>,
    #[serde(default)]
    pub fc2_embed_url: Option<String>,
    #[serde(default)]
    pub fc2_url: Option<String>,
    #[serde(default)]
    pub price_jpy: Option<f64>,
    #[serde(default)]
    pub sale_status: Option<String>,
    #[serde(default)]
    pub mosaic: Option<String>,
    #[serde(default)]
    pub likes: Option<f64>,
    #[serde(default)]
    pub dislikes: Option<f64>,
    #[serde(default)]
    pub missav_linked: Option<bool>,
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
    pub cnsub: Option<bool>,
    #[serde(default)]
    pub files_count: Option<f64>,
    #[serde(default)]
    pub created_at: Option<String>,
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
    #[serde(default)]
    pub error: Option<String>,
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

    #[test]
    fn all_providers_lists_all_ten() {
        assert_eq!(ALL_PROVIDERS.len(), 10);
        assert_eq!(ALL_PROVIDERS[0], "fanza");
        assert_eq!(ALL_PROVIDERS[9], "javarch");
        assert!(ALL_PROVIDERS.contains(&"javlibrary"));
        assert!(ALL_PROVIDERS.contains(&"javbus"));
        assert!(ALL_PROVIDERS.contains(&"dti"));
    }

    #[test]
    fn parse_javlibrary_fixture() {
        let raw = r#"{
          "q": "SSIS-001",
          "source": "javlibrary",
          "result": {
            "dvdId": "SSIS-001",
            "titleEn": "Sample Title",
            "site": "javlibrary",
            "extra": {
              "pageUrl": "https://www.javlibrary.com/en/?v=javli12345",
              "rating": 8.4
            }
          }
        }"#;
        let resp: MovieResponse = serde_json::from_str(raw).unwrap();
        assert_eq!(resp.source.as_deref(), Some("javlibrary"));
        let extra = resp.result.unwrap().extra.unwrap();
        assert_eq!(extra.rating, Some(8.4));
        assert!(extra.page_url.unwrap().contains("javlibrary"));
    }

    #[test]
    fn parse_javbus_fixture() {
        let raw = r#"{
          "q": "ABP-123",
          "source": "javbus",
          "result": {
            "dvdId": "ABP-123",
            "titleEn": null,
            "titleJa": "タイトル",
            "site": "javbus",
            "extra": {
              "pageUrl": "https://www.javbus.com/ABP-123",
              "downloadLinks": [
                {
                  "name": "ABP-123-C.mp4",
                  "hash": "0123456789abcdef0123456789abcdef01234567",
                  "magnet": "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567",
                  "url": null,
                  "size": 1642824990,
                  "hd": true,
                  "cnsub": true,
                  "filesCount": null,
                  "createdAt": "2024-05-01"
                }
              ]
            }
          }
        }"#;
        let resp: MovieResponse = serde_json::from_str(raw).unwrap();
        assert_eq!(resp.source.as_deref(), Some("javbus"));
        let links = resp.result.unwrap().extra.unwrap().download_links;
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].hd, Some(true));
        assert_eq!(links[0].cnsub, Some(true));
        assert_eq!(links[0].created_at.as_deref(), Some("2024-05-01"));
    }

    #[test]
    fn parse_dti_fixture() {
        let raw = r#"{
          "q": "070321_001",
          "source": "dti",
          "result": {
            "dvdId": "070321_001",
            "titleJa": "無修正",
            "site": "dti",
            "extra": {
              "pageUrl": "https://www.1pondo.tv/movies/070321_001/",
              "score": 4.2
            }
          }
        }"#;
        let resp: MovieResponse = serde_json::from_str(raw).unwrap();
        assert_eq!(resp.source.as_deref(), Some("dti"));
        let extra = resp.result.unwrap().extra.unwrap();
        assert_eq!(extra.score, Some(4.2));
        assert_eq!(extra.rating, None);
    }

    #[test]
    fn parse_javarch_fixture() {
        let raw = r#"{
          "q": "FC2-PPV-1234567",
          "source": "javarch",
          "result": {
            "dvdId": "FC2-PPV-1234567",
            "titleJa": "個人撮影",
            "site": "javarch",
            "extra": {
              "pageUrl": "https://javarch.com/works/fc2-ppv-1234567",
              "fc2Url": "https://adult.contents.fc2.com/article/1234567/",
              "fc2EmbedUrl": "https://adult.contents.fc2.com/embed/1234567",
              "priceJpy": 1980,
              "saleStatus": "on_sale",
              "mosaic": "unknown",
              "likes": 120,
              "dislikes": 3,
              "missavLinked": true
            }
          }
        }"#;
        let resp: MovieResponse = serde_json::from_str(raw).unwrap();
        assert_eq!(resp.source.as_deref(), Some("javarch"));
        let extra = resp.result.unwrap().extra.unwrap();
        assert_eq!(
            extra.fc2_url.as_deref(),
            Some("https://adult.contents.fc2.com/article/1234567/")
        );
        assert_eq!(
            extra.fc2_embed_url.as_deref(),
            Some("https://adult.contents.fc2.com/embed/1234567")
        );
        assert_eq!(extra.price_jpy, Some(1980.0));
        assert_eq!(extra.sale_status.as_deref(), Some("on_sale"));
        assert_eq!(extra.mosaic.as_deref(), Some("unknown"));
        assert_eq!(extra.likes, Some(120.0));
        assert_eq!(extra.dislikes, Some(3.0));
        assert_eq!(extra.missav_linked, Some(true));
    }
}
