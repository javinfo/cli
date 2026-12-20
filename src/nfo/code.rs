//! Extract and normalize a DVD / product code from a path.

use std::path::Path;

use regex::Regex;
use std::sync::LazyLock;

static RE_FC2: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\bFC2[-_ ]?(?:PPV[-_ ]?)?(\d{5,8})\b").expect("fc2"));
static RE_PREFIXED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(\d{3}[A-Z]{2,6})[-_ ]?(\d{2,5})\b").expect("prefixed")
});
static RE_HEYDOUGA: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\bHEYDOUGA[-_ ]?(\d{4})[-_ ]?(\d{3,5})\b").expect("heydouga")
});
static RE_DTI_STUDIO_CODE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(C0930|H4610|H0930)[-_ ]?([A-Z]{0,6}\d{2,8}[A-Z]?)\b")
        .expect("dti studio code")
});
static RE_HEYZO: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\bHEYZO[-_ ]?(\d{4})\b").expect("heyzo"));
static RE_KIN8: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\bKIN8(?:TENGOKU)?[-_ ]?(\d{4})\b").expect("kin8"));
static RE_DTI_DATE_PREFIXED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(?:1PONDO|10MUSUME|PACOPACOMAMA|MURAMURA|CARIBBEANCOM|CARIB)[-_ ]?(\d{6})[-_](\d{2,3})\b",
    )
    .expect("dti date prefixed")
});
static RE_STD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b([A-Z]{2,7})[-_ ]?(\d{2,5})\b").expect("std"));
static RE_DTI_DATE_BARE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b(\d{6})[_-](\d{2,3})\b").expect("dti date bare"));
static RE_PART: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:[-_ ](?:cd|pt|part)[-_ ]?(\d+)|[-_]([A-D]))\s*$").expect("part")
});
static RE_JUNK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:^|[-_. \[\]()])(1080p|720p|480p|2160p|4k|bluray|blu-ray|webrip|web-dl|uncensored|uncen|leak|leaked|subtitle|subbed)(?:$|[-_. \[\]()])",
    )
    .expect("junk")
});

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedCode {
    pub code: String,
    /// `cd1`, `A`, … when the filename looks like a multi-part.
    pub part: Option<String>,
}

pub fn parse_from_path(path: &Path) -> Option<ParsedCode> {
    if let Some(stem) = path.file_stem().and_then(|s| s.to_str())
        && let Some(parsed) = parse_stem(stem)
    {
        return Some(parsed);
    }
    path.parent()
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
        .and_then(parse_stem)
}

pub fn parse_stem(raw: &str) -> Option<ParsedCode> {
    let stripped = strip_junk(raw);
    let (body, part) = split_part(&stripped);

    if let Some(c) = RE_FC2.captures(&body) {
        let num = c.get(1)?.as_str();
        return Some(ParsedCode {
            code: format!("FC2-PPV-{num}"),
            part,
        });
    }
    if let Some(c) = RE_PREFIXED.captures(&body) {
        let maker = c.get(1)?.as_str().to_ascii_uppercase();
        let num = c.get(2)?.as_str();
        return Some(ParsedCode {
            code: format!("{maker}-{num}"),
            part,
        });
    }
    if let Some(c) = RE_HEYDOUGA.captures(&body) {
        let pid = c.get(1)?.as_str();
        let num = c.get(2)?.as_str();
        return Some(ParsedCode {
            code: format!("HEYDOUGA-{pid}-{num}"),
            part,
        });
    }
    if let Some(c) = RE_DTI_STUDIO_CODE.captures(&body) {
        let studio = c.get(1)?.as_str().to_ascii_uppercase();
        let item = c.get(2)?.as_str().to_ascii_uppercase();
        return Some(ParsedCode {
            code: format!("{studio}-{item}"),
            part,
        });
    }
    if let Some(c) = RE_HEYZO.captures(&body) {
        let num = c.get(1)?.as_str();
        return Some(ParsedCode {
            code: format!("HEYZO-{num}"),
            part,
        });
    }
    if let Some(c) = RE_KIN8.captures(&body) {
        let num = c.get(1)?.as_str();
        return Some(ParsedCode {
            code: format!("KIN8-{num}"),
            part,
        });
    }
    if let Some(c) = RE_DTI_DATE_PREFIXED.captures(&body) {
        let date = c.get(1)?.as_str();
        let ep = c.get(2)?.as_str();
        return Some(ParsedCode {
            code: format!("{date}_{ep}"),
            part,
        });
    }
    if let Some(c) = RE_STD.captures(&body) {
        let prefix = c.get(1)?.as_str().to_ascii_uppercase();
        if matches!(prefix.as_str(), "CD" | "PT" | "PART" | "HD" | "FHD" | "UHD") {
            return None;
        }
        let num = c.get(2)?.as_str();
        return Some(ParsedCode {
            code: format!("{prefix}-{num}"),
            part,
        });
    }
    if let Some(c) = RE_DTI_DATE_BARE.captures(&body) {
        let date = c.get(1)?.as_str();
        let ep = c.get(2)?.as_str();
        return Some(ParsedCode {
            code: format!("{date}_{ep}"),
            part,
        });
    }
    None
}

fn strip_junk(s: &str) -> String {
    RE_JUNK.replace_all(s, " ").into_owned()
}

fn split_part(s: &str) -> (String, Option<String>) {
    if let Some(c) = RE_PART.captures(s) {
        let part = c
            .get(1)
            .map(|m| format!("cd{}", m.as_str()))
            .or_else(|| c.get(2).map(|m| m.as_str().to_ascii_uppercase()));
        let end = c.get(0).map(|m| m.start()).unwrap_or(s.len());
        return (s[..end].to_string(), part);
    }
    (s.to_string(), None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn parses_common_stems() {
        let cases = [
            ("SSIS-001.mp4", "SSIS-001", None),
            ("ssis001.mkv", "SSIS-001", None),
            ("[SSIS-001] foo.mp4", "SSIS-001", None),
            ("SSIS-001-uncensored-1080p-cd1.mkv", "SSIS-001", Some("cd1")),
            ("FC2-PPV-1234567.mp4", "FC2-PPV-1234567", None),
            ("fc2ppv_1234567.mp4", "FC2-PPV-1234567", None),
            ("300MIUM-001.mp4", "300MIUM-001", None),
            ("SSIS-001-A.mp4", "SSIS-001", Some("A")),
        ];
        for (name, code, part) in cases {
            let got = parse_from_path(Path::new(name)).expect(name);
            assert_eq!(got.code, code, "{name}");
            assert_eq!(got.part.as_deref(), part, "{name}");
        }
        assert!(parse_from_path(Path::new("vacation.mp4")).is_none());
    }

    #[test]
    fn falls_back_to_parent_folder() {
        let p = Path::new("/videos/SSIS-001/movie.mp4");
        let got = parse_from_path(p).unwrap();
        assert_eq!(got.code, "SSIS-001");
    }

    #[test]
    fn parses_dti_and_uncensored_stems() {
        let cases = [
            ("heydouga-4039-2550.mp4", "HEYDOUGA-4039-2550", None),
            ("HEYDOUGA_4083_0379_1080p.mkv", "HEYDOUGA-4083-0379", None),
            ("heydouga 4009 241.mp4", "HEYDOUGA-4009-241", None),
            ("c0930-ki230101.mp4", "C0930-KI230101", None),
            ("h4610-ori1234.mkv", "H4610-ORI1234", None),
            ("h0930-ki220501.mp4", "H0930-KI220501", None),
            ("h0930_ki220501_1080p.mp4", "H0930-KI220501", None),
            ("HEYZO-3931.mp4", "HEYZO-3931", None),
            ("heyzo_0123-cd1.mp4", "HEYZO-0123", Some("cd1")),
            ("KIN8-3724.mp4", "KIN8-3724", None),
            ("kin8tengoku-3724.mp4", "KIN8-3724", None),
            ("1pondo-061711_117.mp4", "061711_117", None),
            ("10musume_100524-01.mkv", "100524_01", None),
            ("pacopacomama-010203_001.mp4", "010203_001", None),
            ("muramura_020304_02.mp4", "020304_02", None),
            ("carib-030405-001.mp4", "030405_001", None),
            ("caribbeancom_030405_001.mp4", "030405_001", None),
            ("070321_001.mp4", "070321_001", None),
            ("121616-005.mp4", "121616_005", None),
        ];
        for (name, code, part) in cases {
            let got = parse_from_path(Path::new(name)).expect(name);
            assert_eq!(got.code, code, "{name}");
            assert_eq!(got.part.as_deref(), part, "{name}");
        }
    }
}
