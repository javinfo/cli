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
    pub jacket_full_url: Option<String>,
    #[serde(default)]
    pub site: Option<String>,
    #[serde(default)]
    pub extra: Option<MovieExtra>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MovieExtra {
    #[serde(default)]
    pub page_url: Option<String>,
    #[serde(default)]
    pub streams: Option<Streams>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Streams {
    pub master: String,
    #[serde(default)]
    pub variants: Vec<String>,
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
}
