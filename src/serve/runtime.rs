//! Runtime paths for the serve daemon (socket, pid, log, state).

use std::fs;
use std::path::PathBuf;

use color_eyre::eyre::{Context, Result};
use serde::{Deserialize, Serialize};

const DIR_NAME: &str = "javinfo";

#[derive(Debug, Clone)]
pub struct RuntimePaths {
    pub dir: PathBuf,
    pub sock: PathBuf,
    pub pid: PathBuf,
    pub log: PathBuf,
    pub state: PathBuf,
}

impl RuntimePaths {
    pub fn resolve() -> Result<Self> {
        let dir = runtime_dir()?;
        Ok(Self {
            sock: dir.join("serve.sock"),
            pid: dir.join("serve.pid"),
            log: dir.join("serve.log"),
            state: dir.join("serve.state"),
            dir,
        })
    }

    pub fn ensure_dir(&self) -> Result<()> {
        fs::create_dir_all(&self.dir).with_context(|| {
            format!(
                "could not create runtime directory {} — check permissions",
                self.dir.display()
            )
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&self.dir, fs::Permissions::from_mode(0o700));
        }
        Ok(())
    }

    pub fn cleanup_stale(&self) {
        let _ = fs::remove_file(&self.sock);
        let _ = fs::remove_file(&self.pid);
        let _ = fs::remove_file(&self.state);
    }
}

fn runtime_dir() -> Result<PathBuf> {
    if let Ok(xdg) = std::env::var("XDG_RUNTIME_DIR") {
        let p = PathBuf::from(xdg.trim());
        if !p.as_os_str().is_empty() {
            return Ok(p.join(DIR_NAME));
        }
    }
    let uid = current_uid();
    Ok(PathBuf::from(format!("/tmp/{DIR_NAME}-{uid}")))
}

#[cfg(unix)]
fn current_uid() -> u32 {
    unsafe { libc::getuid() }
}

#[cfg(not(unix))]
fn current_uid() -> u32 {
    0
}

/// Written when the daemon is ready (mode 0600).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServeStateFile {
    pub pid: u32,
    pub port: u16,
    pub bind: String,
    pub max_height: u32,
    pub started_at_unix: u64,
}

impl ServeStateFile {
    pub fn write(&self, path: &std::path::Path) -> Result<()> {
        let raw = serde_json::to_string_pretty(self).context("could not serialize serve.state")?;
        fs::write(path, raw).with_context(|| {
            format!("could not write serve state to {}", path.display())
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }

    #[allow(dead_code)]
    pub fn read(path: &std::path::Path) -> Result<Self> {
        let raw = fs::read_to_string(path).with_context(|| {
            format!("could not read serve state at {}", path.display())
        })?;
        serde_json::from_str(&raw).with_context(|| {
            format!("serve state at {} is corrupt — try `javinfo serve stop`", path.display())
        })
    }
}

pub fn write_pid(path: &std::path::Path, pid: u32) -> Result<()> {
    fs::write(path, format!("{pid}\n")).with_context(|| {
        format!("could not write pid file {}", path.display())
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

pub fn read_pid(path: &std::path::Path) -> Option<u32> {
    fs::read_to_string(path)
        .ok()
        .and_then(|s| s.trim().parse().ok())
}

/// True if `pid` looks alive (Unix: `kill(pid, 0)`).
pub fn pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(unix)]
    {
        // SAFETY: signal 0 only checks existence / permission.
        let rc = unsafe { libc::kill(pid as i32, 0) };
        rc == 0
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        false
    }
}

pub fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn require_unix_control() -> Result<()> {
    #[cfg(unix)]
    {
        Ok(())
    }
    #[cfg(not(unix))]
    {
        use color_eyre::eyre::eyre;
        Err(eyre!(
            "serve / open needs Unix (control socket + process control) — not available on this OS yet"
        ))
    }
}
