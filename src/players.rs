//! Detect and launch local video clients (VLC, mpv, …).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use color_eyre::eyre::{bail, Context, Result};

/// Known client ids for `--with` / config `[players]`.
/// First matching binary on `PATH` wins for each id.
const KNOWN: &[(&str, &[&str])] = &[
    ("vlc", &["vlc"]),
    ("mpv", &["mpv"]),
    ("ffplay", &["ffplay"]),
    ("iina", &["iina"]),
    ("celluloid", &["celluloid"]),
    ("smplayer", &["smplayer"]),
];

/// Scan `PATH` for known video clients. Returns id → absolute path.
pub fn discover() -> BTreeMap<String, String> {
    let mut found = BTreeMap::new();
    for &(id, bins) in KNOWN {
        for bin in bins {
            if let Some(path) = find_on_path(bin) {
                found.insert(id.to_string(), path.display().to_string());
                break;
            }
        }
    }
    found
}

/// Human-readable list of configured players (for bare `--with` / errors).
pub fn format_available(players: &BTreeMap<String, String>) -> String {
    if players.is_empty() {
        let known = known_ids().join(", ");
        return format!(
            "no players in config — run `javinfo login` to scan PATH\n\
             known ids: {known}"
        );
    }
    let mut lines = Vec::with_capacity(players.len() + 1);
    lines.push("available players (from config):".to_string());
    for (id, exe) in players {
        lines.push(format!("  {id:<10} {exe}"));
    }
    lines.push("usage: javinfo open <code> --with <player>".to_string());
    lines.join("\n")
}

/// Resolve a player path: config entry, else PATH lookup by id/binary name.
pub fn resolve(players: &BTreeMap<String, String>, name: &str) -> Result<PathBuf> {
    let name = name.trim();
    if name.is_empty() {
        bail!("{}", format_available(players));
    }

    // Absolute / relative path given directly.
    if name.contains('/') || name.contains('\\') {
        let p = PathBuf::from(name);
        if p.is_file() {
            return Ok(p);
        }
        bail!("no player binary at `{name}` — check the path");
    }

    let key = name.to_ascii_lowercase();
    if let Some(path) = players.get(&key) {
        let p = PathBuf::from(path);
        if p.is_file() {
            return Ok(p);
        }
        // Stale config path — fall through to PATH.
    }

    if let Some(path) = find_on_path(&key) {
        return Ok(path);
    }

    // Try known aliases (e.g. user typed the binary name).
    for &(id, bins) in KNOWN {
        if id == key || bins.iter().any(|b| *b == key) {
            for bin in bins {
                if let Some(path) = find_on_path(bin) {
                    return Ok(path);
                }
            }
        }
    }

    bail!(
        "player `{name}` not found on PATH or in config\n{}",
        format_available(players)
    );
}

/// Spawn the player with `url` and return immediately (detached).
pub fn launch(exe: &Path, url: &str) -> Result<()> {
    let name = exe
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    let mut cmd = Command::new(exe);
    match name.as_str() {
        // Prefer GUI open; still works headless as `vlc <url>`.
        "vlc" => {
            cmd.arg("--open").arg(url);
        }
        "ffplay" => {
            cmd.arg("-loglevel").arg("error").arg(url);
        }
        "mpv" => {
            cmd.arg("--cache=yes")
                .arg("--cache-on-disk=yes")
                .arg("--demuxer-lavf-o=hls_playlist_type=vod,extension_picky=0,reconnect=1,reconnect_streamed=1,reconnect_on_network_error=1,reconnect_delay_max=5")
                .arg(url);
        }
        // iina, celluloid, smplayer, …
        _ => {
            cmd.arg(url);
        }
    }

    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    // Detach from the CLI session on Unix so exiting javinfo does not kill the player.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: only sets the child to a new session before exec.
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }

    cmd.spawn().with_context(|| {
        format!(
            "could not start player at {} — is it installed and executable?",
            exe.display()
        )
    })?;
    Ok(())
}

pub fn known_ids() -> Vec<&'static str> {
    KNOWN.iter().map(|(id, _)| *id).collect()
}

pub fn find_on_path(bin: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(bin);
        if is_executable(&candidate) {
            return Some(candidate);
        }
        #[cfg(windows)]
        {
            for ext in ["exe", "cmd", "bat"] {
                let with_ext = dir.join(format!("{bin}.{ext}"));
                if is_executable(&with_ext) {
                    return Some(with_ext);
                }
            }
        }
    }
    None
}

fn is_executable(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .map(|m| m.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_ids_include_vlc_mpv() {
        let ids = known_ids();
        assert!(ids.contains(&"vlc"));
        assert!(ids.contains(&"mpv"));
    }

    #[test]
    fn resolve_path_literal() {
        // /bin/sh exists on virtually every Unix CI image.
        #[cfg(unix)]
        {
            let map = BTreeMap::new();
            let p = resolve(&map, "/bin/sh").unwrap();
            assert!(p.ends_with("sh"));
        }
    }

    #[test]
    fn format_available_empty_and_filled() {
        let empty = BTreeMap::new();
        let msg = format_available(&empty);
        assert!(msg.contains("no players"));
        assert!(msg.contains("vlc"));

        let mut filled = BTreeMap::new();
        filled.insert("vlc".into(), "/usr/bin/vlc".into());
        let msg = format_available(&filled);
        assert!(msg.contains("vlc"));
        assert!(msg.contains("/usr/bin/vlc"));
        assert!(msg.contains("usage:"));
    }
}
