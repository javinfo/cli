//! Local config under `$XDG_CONFIG_HOME/javinfo` (fallback `~/.config/javinfo`).

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use color_eyre::eyre::{bail, eyre, Context, Result};
use serde::{Deserialize, Serialize};

const ENV_API_KEY: &str = "JAVINFO_API_KEY";
const CONFIG_FILE: &str = "config.toml";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Config {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,

    /// Override API base URL (default: https://api.javinfo.dev).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,

    /// Video clients discovered at `javinfo login` (id → executable path).
    /// Used by `javinfo open --with <id>`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub players: BTreeMap<String, String>,

    /// Defaults for `javinfo download`.
    #[serde(default, skip_serializing_if = "DownloadConfig::is_empty")]
    pub download: DownloadConfig,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadConfig {
    /// Base output directory (default: `~/Downloads`). Supports leading `~/`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,

    /// Default container format (`mp4` or `mkv`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,

    /// Default max HLS variant height (default: `1080`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_height: Option<u32>,

    /// Default concurrent segment downloads (default: `8`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub concurrency: Option<usize>,

    /// Default downloader backend (`builtin` or `aria2c`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub downloader: Option<String>,

    /// Upstream HTTP/HTTPS/SOCKS5 proxy URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy: Option<String>,

    /// Segment fallback policy (`any-variant`, `same-variant`, `none`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub segment_fallback: Option<String>,

    /// Path to `aria2c` executable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aria2c_path: Option<String>,

    /// Extra arguments passed to `aria2c`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aria2c_args: Vec<String>,
}

impl DownloadConfig {
    pub fn is_empty(&self) -> bool {
        self.dir.is_none()
            && self.format.is_none()
            && self.max_height.is_none()
            && self.concurrency.is_none()
            && self.downloader.is_none()
            && self.proxy.is_none()
            && self.segment_fallback.is_none()
            && self.aria2c_path.is_none()
            && self.aria2c_args.is_empty()
    }
}

impl Config {
    pub fn config_dir() -> Result<PathBuf> {
        directories::ProjectDirs::from("", "", "javinfo")
            .map(|d| d.config_dir().to_path_buf())
            .ok_or_else(|| {
                eyre!("could not find a config directory — is HOME (or XDG_CONFIG_HOME) set?")
            })
    }

    pub fn config_path() -> Result<PathBuf> {
        Ok(Self::config_dir()?.join(CONFIG_FILE))
    }

    /// Load from disk. Missing file → empty config (not an error).
    pub fn load() -> Result<Self> {
        let path = Self::config_path()?;
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(&path).with_context(|| {
            format!(
                "could not read config at {} — check permissions",
                path.display()
            )
        })?;
        let cfg: Self = toml::from_str(&raw).with_context(|| {
            format!(
                "config at {} is not valid TOML — fix it or delete the file and run `javinfo login`",
                path.display()
            )
        })?;
        Ok(cfg)
    }

    pub fn save(&self) -> Result<PathBuf> {
        let dir = Self::config_dir()?;
        fs::create_dir_all(&dir).with_context(|| {
            format!("could not create config directory {}", dir.display())
        })?;
        let path = dir.join(CONFIG_FILE);
        let raw = toml::to_string_pretty(self).context("could not serialize config")?;
        fs::write(&path, raw).with_context(|| {
            format!("could not write config to {} — check permissions", path.display())
        })?;
        set_private_mode(&path)?;
        Ok(path)
    }

    /// Env `JAVINFO_API_KEY` wins over the file.
    pub fn resolve_api_key(&self) -> Result<String> {
        if let Ok(key) = std::env::var(ENV_API_KEY) {
            let key = key.trim().to_string();
            if !key.is_empty() {
                return Ok(key);
            }
        }
        match self.api_key.as_deref().map(str::trim).filter(|k| !k.is_empty()) {
            Some(key) => Ok(key.to_string()),
            None => {
                bail!(
                    "no API key set — run `javinfo login` or export {ENV_API_KEY} (get a key at https://app.javinfo.dev)"
                );
            }
        }
    }

    pub fn base_url(&self) -> String {
        self.base_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(crate::api::DEFAULT_BASE_URL)
            .trim_end_matches('/')
            .to_string()
    }

    /// Resolve the default download base directory:
    /// `config.download.dir` (with `~/` expansion) → user Downloads dir (`~/Downloads`) → `.`.
    pub fn download_dir(&self) -> PathBuf {
        if let Some(raw) = self
            .download
            .dir
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return expand_tilde(raw);
        }
        default_downloads_dir()
    }
}

pub fn default_downloads_dir() -> PathBuf {
    if let Some(dirs) = directories::UserDirs::new() {
        if let Some(dl) = dirs.download_dir() {
            return dl.to_path_buf();
        }
        return dirs.home_dir().join("Downloads");
    }
    PathBuf::from("Downloads")
}

pub fn expand_tilde(raw: &str) -> PathBuf {
    if raw == "~"
        && let Some(dirs) = directories::UserDirs::new()
    {
        return dirs.home_dir().to_path_buf();
    }
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\"))
        && let Some(dirs) = directories::UserDirs::new()
    {
        return dirs.home_dir().join(rest);
    }
    PathBuf::from(raw)
}

#[cfg(unix)]
fn set_private_mode(path: &std::path::Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let perms = fs::Permissions::from_mode(0o600);
    fs::set_permissions(path, perms).with_context(|| {
        format!(
            "could not set private permissions (0600) on {}",
            path.display()
        )
    })?;
    Ok(())
}

#[cfg(not(unix))]
fn set_private_mode(_path: &std::path::Path) -> Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_minimal_toml() {
        let cfg: Config = toml::from_str(r#"api_key = "jvi_test""#).unwrap();
        assert_eq!(cfg.api_key.as_deref(), Some("jvi_test"));
        assert!(cfg.players.is_empty());
    }

    #[test]
    fn parse_players_table() {
        let cfg: Config = toml::from_str(
            r#"
api_key = "jvi_test"
[players]
vlc = "/usr/bin/vlc"
mpv = "/usr/bin/mpv"
"#,
        )
        .unwrap();
        assert_eq!(cfg.players.get("vlc").map(String::as_str), Some("/usr/bin/vlc"));
        assert_eq!(cfg.players.get("mpv").map(String::as_str), Some("/usr/bin/mpv"));
    }

    #[test]
    fn parse_download_table() {
        let cfg: Config = toml::from_str(
            r#"
api_key = "jvi_test"
[download]
dir = "~/Videos/JAV"
format = "mkv"
max_height = 720
concurrency = 12
downloader = "aria2c"
proxy = "socks5h://127.0.0.1:1080"
aria2c_path = "/usr/bin/aria2c"
aria2c_args = ["-x", "8", "-s", "8"]
"#,
        )
        .unwrap();
        assert_eq!(cfg.download.dir.as_deref(), Some("~/Videos/JAV"));
        assert_eq!(cfg.download.format.as_deref(), Some("mkv"));
        assert_eq!(cfg.download.max_height, Some(720));
        assert_eq!(cfg.download.concurrency, Some(12));
        assert_eq!(cfg.download.downloader.as_deref(), Some("aria2c"));
        assert_eq!(cfg.download.proxy.as_deref(), Some("socks5h://127.0.0.1:1080"));
        assert_eq!(cfg.download.aria2c_path.as_deref(), Some("/usr/bin/aria2c"));
        assert_eq!(cfg.download.aria2c_args, vec!["-x", "8", "-s", "8"]);
        assert!(!cfg.download.is_empty());
    }
}
