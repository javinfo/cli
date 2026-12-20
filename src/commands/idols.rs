//! Performer search (`POST /idols`) and lookup (`GET /idols/{id}`).

use std::fmt::Write;

use clap::{Parser, ValueEnum};
use color_eyre::eyre::{bail, Result};
use tracing::info;

use crate::api::{IdolFilter, IdolResponse, IdolsRequest, IdolsResponse, JavinfoClient};

#[allow(dead_code)] // Wired in Wave 3
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum IdolSourceArg {
    Javdatabase,
    Dmm,
}

impl IdolSourceArg {
    #[allow(dead_code)] // Wired in Wave 3
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Javdatabase => "javdatabase",
            Self::Dmm => "dmm",
        }
    }
}

#[allow(dead_code)] // Wired in Wave 3
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum IdolSortArg {
    Relevance,
    Name,
    Age,
    Debut,
    Height,
}

impl IdolSortArg {
    #[allow(dead_code)] // Wired in Wave 3
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Relevance => "relevance",
            Self::Name => "name",
            Self::Age => "age",
            Self::Debut => "debut",
            Self::Height => "height",
        }
    }
}

#[allow(dead_code)] // Wired in Wave 3
#[derive(Debug, Parser)]
pub struct IdolsArgs {
    /// Performer name query (optional if at least one filter flag is set).
    pub q: Option<String>,

    /// Restrict source (`javdatabase` or `dmm`).
    #[arg(long, value_enum)]
    pub source: Option<IdolSourceArg>,

    /// Filter by tag.
    #[arg(long)]
    pub tag: Option<String>,

    /// Filter by cup size.
    #[arg(long)]
    pub cup: Option<String>,

    /// Filter by blood type.
    #[arg(long)]
    pub blood: Option<String>,

    /// Filter by zodiac sign.
    #[arg(long)]
    pub sign: Option<String>,

    /// Filter by birthplace.
    #[arg(long)]
    pub birthplace: Option<String>,

    /// Filter by hair color.
    #[arg(long)]
    pub hair_color: Option<String>,

    /// Filter by hair length.
    #[arg(long)]
    pub hair_length: Option<String>,

    /// Minimum age.
    #[arg(long)]
    pub age_min: Option<f64>,

    /// Maximum age.
    #[arg(long)]
    pub age_max: Option<f64>,

    /// Minimum height in cm.
    #[arg(long)]
    pub height_min: Option<f64>,

    /// Maximum height in cm.
    #[arg(long)]
    pub height_max: Option<f64>,

    /// Sort order (`relevance`, `name`, `age`, `debut`, `height`).
    #[arg(long, value_enum)]
    pub sort: Option<IdolSortArg>,

    /// Page number (1-indexed).
    #[arg(long)]
    pub page: Option<u32>,

    /// Results per page.
    #[arg(long)]
    pub num: Option<u32>,

    /// Print full JSON response instead of human text.
    #[arg(long)]
    pub json: bool,
}

#[allow(dead_code)] // Wired in Wave 3
#[derive(Debug, Parser)]
pub struct IdolArgs {
    /// Performer ID (from `javinfo idols`).
    pub id: String,

    /// Print full JSON response instead of human text.
    #[arg(long)]
    pub json: bool,
}

#[allow(dead_code)] // Wired in Wave 3
pub async fn run_list(args: IdolsArgs) -> Result<()> {
    let req = build_request(&args)?;
    let client = JavinfoClient::from_config()?;
    info!(q = %req.q, "POST /idols");

    let resp = client.idols(&req).await?;

    if args.json {
        println!("{}", serde_json::to_string_pretty(&resp)?);
        return Ok(());
    }

    print!("{}", format_idols(&resp));
    Ok(())
}

#[allow(dead_code)] // Wired in Wave 3
pub async fn run_get(args: IdolArgs) -> Result<()> {
    let id = args.id.trim();
    if id.is_empty() {
        bail!("no idol id given — example: `javinfo idol <id>`");
    }

    let client = JavinfoClient::from_config()?;
    info!(id, "GET /idols/{{id}}");

    let resp = client.idol(id).await?;

    if args.json {
        println!("{}", serde_json::to_string_pretty(&resp)?);
        return Ok(());
    }

    print!("{}", format_idol(&resp));
    Ok(())
}

fn build_request(args: &IdolsArgs) -> Result<IdolsRequest> {
    let q = args.q.as_deref().map(str::trim).unwrap_or("").to_string();

    let filter = IdolFilter {
        source: args.source.map(|s| s.as_str().to_string()),
        tag: trim_opt(args.tag.as_deref()),
        cup: trim_opt(args.cup.as_deref()),
        blood: trim_opt(args.blood.as_deref()),
        sign: trim_opt(args.sign.as_deref()),
        birthplace: trim_opt(args.birthplace.as_deref()),
        hair_color: trim_opt(args.hair_color.as_deref()),
        hair_length: trim_opt(args.hair_length.as_deref()),
        age_min: args.age_min,
        age_max: args.age_max,
        height_min: args.height_min,
        height_max: args.height_max,
    };

    let has_filter = filter.source.is_some()
        || filter.tag.is_some()
        || filter.cup.is_some()
        || filter.blood.is_some()
        || filter.sign.is_some()
        || filter.birthplace.is_some()
        || filter.hair_color.is_some()
        || filter.hair_length.is_some()
        || filter.age_min.is_some()
        || filter.age_max.is_some()
        || filter.height_min.is_some()
        || filter.height_max.is_some();

    if q.is_empty() && !has_filter {
        bail!(
            "provide a name query or at least one filter — \
             example: `javinfo idols \"yua\"` or `javinfo idols --cup F --sort debut`"
        );
    }

    Ok(IdolsRequest {
        q,
        filter: has_filter.then_some(filter),
        sort: args.sort.map(|s| s.as_str().to_string()),
        page: args.page,
        num: args.num,
    })
}

fn trim_opt(s: Option<&str>) -> Option<String> {
    s.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn format_num(v: f64) -> String {
    if v.fract() == 0.0 {
        format!("{v:.0}")
    } else {
        format!("{v}")
    }
}

fn format_idols(resp: &IdolsResponse) -> String {
    let mut out = String::new();
    let source = if resp.source.trim().is_empty() {
        "?"
    } else {
        resp.source.trim()
    };

    match resp.total {
        Some(total) => {
            let _ = writeln!(out, "source={source}  showing {}/{total}", resp.count);
        }
        None => {
            let _ = writeln!(out, "source={source}  showing {}", resp.count);
        }
    }

    if resp.results.is_empty() {
        let _ = writeln!(out, "no results");
        return out;
    }

    let id_w = resp.results.iter().map(|i| i.id.len()).max().unwrap_or(0);
    let name_w = resp
        .results
        .iter()
        .map(|i| i.name.as_deref().unwrap_or("-").len())
        .max()
        .unwrap_or(0);
    let ja_w = resp
        .results
        .iter()
        .map(|i| i.name_ja.as_deref().unwrap_or("-").chars().count())
        .max()
        .unwrap_or(0);

    for item in &resp.results {
        let name = item.name.as_deref().unwrap_or("-");
        let name_ja = item.name_ja.as_deref().unwrap_or("-");
        let tags: String = item.tags.iter().take(4).cloned().collect::<Vec<_>>().join(", ");

        let _ = write!(out, "{:<id_w$}  {:<name_w$}  {}", item.id, name, name_ja);
        if !tags.is_empty() {
            let pad = ja_w.saturating_sub(name_ja.chars().count());
            let _ = write!(out, "{}  [{tags}]", " ".repeat(pad));
        }
        out.push('\n');
    }

    out
}

fn format_idol(resp: &IdolResponse) -> String {
    let i = &resp.result;
    let mut out = String::new();

    if !i.id.is_empty() {
        let _ = writeln!(out, "id            {}", i.id);
    }
    if let Some(name) = non_empty(i.name.as_deref()) {
        let _ = writeln!(out, "name          {name}");
    }
    if let Some(name_ja) = non_empty(i.name_ja.as_deref()) {
        let _ = writeln!(out, "name_ja       {name_ja}");
    }
    match (non_empty(i.dob.as_deref()), i.age) {
        (Some(dob), Some(age)) => {
            let _ = writeln!(out, "dob           {dob} (age {})", format_num(age));
        }
        (Some(dob), None) => {
            let _ = writeln!(out, "dob           {dob}");
        }
        (None, Some(age)) => {
            let _ = writeln!(out, "age           {}", format_num(age));
        }
        (None, None) => {}
    }
    if let Some(height) = i.height_cm {
        let _ = writeln!(out, "height        {} cm", format_num(height));
    }
    match (non_empty(i.measurements.as_deref()), non_empty(i.cup.as_deref())) {
        (Some(m), Some(c)) => {
            let _ = writeln!(out, "measurements  {m} ({c} cup)");
        }
        (Some(m), None) => {
            let _ = writeln!(out, "measurements  {m}");
        }
        (None, Some(c)) => {
            let _ = writeln!(out, "cup           {c}");
        }
        (None, None) => {}
    }
    if let Some(blood) = non_empty(i.blood.as_deref()) {
        let _ = writeln!(out, "blood         {blood}");
    }
    if let Some(sign) = non_empty(i.sign.as_deref()) {
        let _ = writeln!(out, "sign          {sign}");
    }
    match (non_empty(i.debut.as_deref()), i.debut_age) {
        (Some(debut), Some(age)) => {
            let _ = writeln!(out, "debut         {debut} (age {})", format_num(age));
        }
        (Some(debut), None) => {
            let _ = writeln!(out, "debut         {debut}");
        }
        (None, Some(age)) => {
            let _ = writeln!(out, "debut_age     {}", format_num(age));
        }
        (None, None) => {}
    }
    if let Some(bp) = non_empty(i.birthplace.as_deref()) {
        let _ = writeln!(out, "birthplace    {bp}");
    }
    if !i.aliases.is_empty() {
        let _ = writeln!(out, "aliases       {}", i.aliases.join(", "));
    }
    if !i.tags.is_empty() {
        let _ = writeln!(out, "tags          {}", i.tags.join(", "));
    }
    if !i.sources.is_empty() {
        let _ = writeln!(out, "sources       {}", i.sources.join(", "));
    }
    if let Some(url) = non_empty(i.page_url.as_deref()) {
        let _ = writeln!(out, "page_url      {url}");
    }

    out
}

fn non_empty(s: Option<&str>) -> Option<&str> {
    s.map(str::trim).filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{Idol, IdolTeaser};

    #[test]
    fn parses_idols_args_and_validates() {
        let empty = IdolsArgs::try_parse_from(["idols"]).unwrap();
        assert!(build_request(&empty).is_err());

        let with_q = IdolsArgs::try_parse_from([
            "idols",
            "yua",
            "--source",
            "dmm",
            "--sort",
            "age",
            "--json",
        ])
        .unwrap();
        assert!(with_q.json);
        let req = build_request(&with_q).unwrap();
        assert_eq!(req.q, "yua");
        assert_eq!(req.sort.as_deref(), Some("age"));
        assert_eq!(req.filter.unwrap().source.as_deref(), Some("dmm"));

        let with_filter =
            IdolsArgs::try_parse_from(["idols", "--cup", "F", "--height-min", "160"]).unwrap();
        let req = build_request(&with_filter).unwrap();
        assert_eq!(req.q, "");
        let filter = req.filter.unwrap();
        assert_eq!(filter.cup.as_deref(), Some("F"));
        assert_eq!(filter.height_min, Some(160.0));
    }

    #[test]
    fn formats_idols_list_and_bio() {
        let list = IdolsResponse {
            q: "yua".into(),
            source: "merged".into(),
            count: 1,
            total: Some(3),
            results: vec![IdolTeaser {
                id: "jd-123".into(),
                name: Some("Yua Sample".into()),
                name_ja: Some("サンプル".into()),
                tags: vec!["a".into(), "b".into(), "c".into(), "d".into(), "e".into()],
                ..Default::default()
            }],
        };
        let out = format_idols(&list);
        assert_eq!(
            out,
            "source=merged  showing 1/3\n\
             jd-123  Yua Sample  サンプル  [a, b, c, d]\n"
        );

        let bio = IdolResponse {
            q: "jd-123".into(),
            source: "merged".into(),
            result: Idol {
                id: "jd-123".into(),
                name: Some("Yua Sample".into()),
                name_ja: Some("サンプル".into()),
                dob: Some("1993-08-16".into()),
                age: Some(31.0),
                height_cm: Some(159.0),
                measurements: Some("83-58-88".into()),
                cup: Some("F".into()),
                blood: Some("A".into()),
                sign: Some("Leo".into()),
                debut: Some("2015-06-01".into()),
                debut_age: Some(21.0),
                birthplace: Some("Nagoya".into()),
                aliases: vec!["Alias One".into()],
                tags: vec!["slim".into()],
                sources: vec!["javdatabase".into(), "dmm".into()],
                page_url: Some("https://example.test/idol".into()),
                ..Default::default()
            },
        };
        let out = format_idol(&bio);
        assert!(out.contains("id            jd-123\n"), "{out}");
        assert!(out.contains("dob           1993-08-16 (age 31)\n"), "{out}");
        assert!(out.contains("height        159 cm\n"), "{out}");
        assert!(out.contains("measurements  83-58-88 (F cup)\n"), "{out}");
        assert!(out.contains("debut         2015-06-01 (age 21)\n"), "{out}");
        assert!(out.contains("sources       javdatabase, dmm\n"), "{out}");
        assert!(out.contains("page_url      https://example.test/idol\n"), "{out}");
    }
}
