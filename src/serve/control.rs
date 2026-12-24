//! Unix-socket control plane for the serve daemon.

use std::path::Path;
use std::time::Duration;

use color_eyre::eyre::{bail, Context, Result, eyre};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::watch;
use tracing::{error, info, warn};

use super::runtime::{self, RuntimePaths, ServeStateFile};
use super::session::{self, Session, SessionMeta};
use super::state::AppState;
use crate::util::net::lan_ip;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum ControlRequest {
    Open {
        code: String,
        #[serde(default)]
        dvd_id: Option<String>,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        jacket_url: Option<String>,
        #[serde(default)]
        provider: Option<String>,
        master: String,
        #[serde(default)]
        variants: Vec<String>,
        #[serde(default)]
        max_height: Option<u32>,
        /// Optional TTL in hours (None = no expiry).
        #[serde(default)]
        ttl_hours: Option<u64>,
    },
    Status,
    Stop,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ControlResponse {
    Open(OpenResponse),
    Status(StatusResponse),
    Stop(StopResponse),
    Err { error: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenResponse {
    pub token: String,
    pub play_url: String,
    pub meta_url: String,
    pub meta: SessionMeta,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatusResponse {
    pub pid: u32,
    pub port: u16,
    pub bind: String,
    pub max_height: u32,
    pub sessions: usize,
    pub lan_base: String,
    pub started_at_unix: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StopResponse {}

/// Accept control connections until shutdown.
pub async fn run_control_server(
    paths: RuntimePaths,
    state: AppState,
    started_at_unix: u64,
    mut shutdown_rx: watch::Receiver<bool>,
    shutdown_tx: watch::Sender<bool>,
) -> Result<()> {
    runtime::require_unix_control()?;
    paths.ensure_dir()?;

    if paths.sock.exists() {
        let _ = std::fs::remove_file(&paths.sock);
    }

    let listener = UnixListener::bind(&paths.sock)
        .with_context(|| format!("bind control socket {}", paths.sock.display()))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&paths.sock, std::fs::Permissions::from_mode(0o600));
    }

    info!(path = %paths.sock.display(), "control socket listening");

    loop {
        tokio::select! {
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    break;
                }
            }
            accept = listener.accept() => {
                match accept {
                    Ok((stream, _)) => {
                        let state = state.clone();
                        let paths = paths.clone();
                        let shutdown_tx = shutdown_tx.clone();
                        tokio::spawn(async move {
                            if let Err(e) = handle_client(
                                stream,
                                state,
                                paths,
                                started_at_unix,
                                shutdown_tx,
                            ).await {
                                warn!("control client error: {e:#}");
                            }
                        });
                    }
                    Err(e) => {
                        if *shutdown_rx.borrow() {
                            break;
                        }
                        error!("control accept: {e}");
                    }
                }
            }
        }
    }

    let _ = std::fs::remove_file(&paths.sock);
    Ok(())
}

async fn handle_client(
    stream: UnixStream,
    state: AppState,
    paths: RuntimePaths,
    started_at_unix: u64,
    shutdown_tx: watch::Sender<bool>,
) -> Result<()> {
    let (reader, mut writer) = stream.into_split();
    let mut lines = BufReader::new(reader).lines();
    let Some(line) = lines.next_line().await? else {
        return Ok(());
    };

    let req: ControlRequest = match serde_json::from_str(&line) {
        Ok(r) => r,
        Err(e) => {
            write_json(
                &mut writer,
                &ControlResponse::Err {
                    error: format!("bad request: {e}"),
                },
            )
            .await?;
            return Ok(());
        }
    };

    let resp = match req {
        ControlRequest::Open {
            code,
            dvd_id,
            title,
            jacket_url,
            provider,
            master,
            variants,
            max_height,
            ttl_hours,
        } => {
            handle_open(
                &state,
                OpenParams {
                    code,
                    dvd_id,
                    title,
                    jacket_url,
                    provider,
                    master,
                    variants,
                    max_height,
                    ttl_hours,
                },
            )
            .await
        }
        ControlRequest::Status => {
            ControlResponse::Status(status_response(&state, started_at_unix))
        }
        ControlRequest::Stop => {
            info!("stop requested via control socket");
            let _ = shutdown_tx.send(true);
            let _ = paths;
            ControlResponse::Stop(StopResponse {})
        }
    };

    write_json(&mut writer, &resp).await?;
    Ok(())
}

struct OpenParams {
    code: String,
    dvd_id: Option<String>,
    title: Option<String>,
    jacket_url: Option<String>,
    provider: Option<String>,
    master: String,
    variants: Vec<String>,
    max_height: Option<u32>,
    ttl_hours: Option<u64>,
}

async fn handle_open(state: &AppState, p: OpenParams) -> ControlResponse {
    if p.code.trim().is_empty() {
        return ControlResponse::Err {
            error: "code cannot be empty".into(),
        };
    }
    if p.master.trim().is_empty() {
        return ControlResponse::Err {
            error: "master stream URL required".into(),
        };
    }

    let max_height = p.max_height.unwrap_or(state.default_max_height);
    let token = session::new_token();
    // The link is the only thing that says how this stream's segments are
    // disguised; anything unrecognised falls back to the missav handling.
    let flavor = crate::serve::flavor::Flavor::detect(&p.master);
    let session = Session {
        token: token.clone(),
        code: p.code.clone(),
        dvd_id: p.dvd_id,
        title: p.title,
        jacket_url: p.jacket_url,
        provider: p.provider,
        master: p.master,
        variants: p.variants,
        max_height,
        flavor,
        base: None,
        alt_bases: Vec::new(),
        consecutive_gaps: 0,
        host_state: std::sync::Arc::new(crate::serve::flavor::SurritHostState::new(false)),
        seg_ext: ".jpeg".to_string(),
        segments: Vec::new(),
        embed_url: None,
        segment_gen: 0,
        refresh_cooldown_until: None,
        refresh_lock: std::sync::Arc::new(tokio::sync::Mutex::new(())),
        created_at: std::time::Instant::now(),
        expires_at: session::ttl_from_hours(p.ttl_hours),
    };

    let meta = session.meta();
    state.sessions.write().await.insert(session);

    let host = lan_ip();
    let playlist = session::playlist_filename(&p.code);
    let play_url = format!("http://{host}:{}/s/{token}/{playlist}", state.port);
    let meta_url = format!("http://{host}:{}/s/{token}/meta.json", state.port);

    info!(code = %p.code, token = %&token[..8.min(token.len())], "session opened");

    ControlResponse::Open(OpenResponse {
        token,
        play_url,
        meta_url,
        meta,
    })
}

fn status_response(state: &AppState, started_at_unix: u64) -> StatusResponse {
    let sessions = state.sessions.try_read().map(|s| s.len()).unwrap_or(0);
    StatusResponse {
        pid: std::process::id(),
        port: state.port,
        bind: state.bind.clone(),
        max_height: state.default_max_height,
        sessions,
        lan_base: format!("http://{}:{}", lan_ip(), state.port),
        started_at_unix,
    }
}

async fn write_json<W: AsyncWriteExt + Unpin>(writer: &mut W, resp: &ControlResponse) -> Result<()> {
    let mut line = serde_json::to_string(resp).context("could not encode control response")?;
    line.push('\n');
    writer.write_all(line.as_bytes()).await?;
    writer.flush().await?;
    Ok(())
}

/// Send one control request and parse the response.
pub async fn rpc(sock: &Path, req: &ControlRequest) -> Result<ControlResponse> {
    runtime::require_unix_control()?;
    let stream = UnixStream::connect(sock).await.with_context(|| {
        format!(
            "could not connect to serve daemon at {} — is it running? try `javinfo serve status`",
            sock.display()
        )
    })?;
    let (reader, mut writer) = stream.into_split();
    let mut line = serde_json::to_string(req).context("could not encode control request")?;
    line.push('\n');
    writer.write_all(line.as_bytes()).await?;
    writer.flush().await?;

    let mut lines = BufReader::new(reader).lines();
    let Some(resp_line) = lines.next_line().await? else {
        bail!("serve daemon closed the control connection without answering");
    };
    let resp: ControlResponse = serde_json::from_str(&resp_line)
        .context("serve daemon returned an unreadable control response")?;
    Ok(resp)
}

pub async fn rpc_open(sock: &Path, req: ControlRequest) -> Result<OpenResponse> {
    match rpc(sock, &req).await? {
        ControlResponse::Open(r) => Ok(r),
        ControlResponse::Err { error } => {
            bail!("serve daemon refused open: {error}");
        }
        other => {
            bail!("serve daemon returned an unexpected reply for open: {other:?}");
        }
    }
}

pub async fn rpc_status(sock: &Path) -> Result<StatusResponse> {
    match rpc(sock, &ControlRequest::Status).await? {
        ControlResponse::Status(r) => Ok(r),
        ControlResponse::Err { error } => {
            bail!("serve daemon refused status: {error}");
        }
        other => {
            bail!("serve daemon returned an unexpected reply for status: {other:?}");
        }
    }
}

pub async fn rpc_stop(sock: &Path) -> Result<()> {
    match rpc(sock, &ControlRequest::Stop).await? {
        ControlResponse::Stop(_) => Ok(()),
        ControlResponse::Err { error } => {
            bail!("serve daemon refused stop: {error}");
        }
        other => {
            bail!("serve daemon returned an unexpected reply for stop: {other:?}");
        }
    }
}

/// True if a live daemon answers status on the socket.
pub async fn daemon_alive(paths: &RuntimePaths) -> bool {
    if !paths.sock.exists() {
        return false;
    }
    match tokio::time::timeout(Duration::from_secs(1), rpc_status(&paths.sock)).await {
        Ok(Ok(_)) => true,
        _ => {
            // Stale socket / dead process
            if let Some(pid) = runtime::read_pid(&paths.pid)
                && !runtime::pid_alive(pid)
            {
                paths.cleanup_stale();
            }
            false
        }
    }
}

/// Spawn `javinfo serve --background-worker ...` and wait until control socket answers.
pub async fn ensure_daemon(
    paths: &RuntimePaths,
    port: u16,
    bind: &str,
    max_height: u32,
) -> Result<()> {
    if daemon_alive(paths).await {
        return Ok(());
    }

    paths.ensure_dir()?;
    paths.cleanup_stale();

    let exe = std::env::current_exe()
        .context("could not find this javinfo binary to start the serve daemon")?;
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&paths.log)
        .with_context(|| {
            format!(
                "could not open serve log at {} — check permissions",
                paths.log.display()
            )
        })?;
    let log_err = log.try_clone().with_context(|| {
        format!(
            "could not open serve log at {} for stderr",
            paths.log.display()
        )
    })?;

    let mut cmd = std::process::Command::new(&exe);
    cmd.arg("serve")
        .arg("--background-worker")
        .arg("--port")
        .arg(port.to_string())
        .arg("--bind")
        .arg(bind)
        .arg("--max-height")
        .arg(max_height.to_string())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::from(log))
        .stderr(std::process::Stdio::from(log_err));

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: runs in child before exec; setsid detaches from controlling terminal.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }

    let child = cmd
        .spawn()
        .context("could not start the serve daemon process")?;
    info!(pid = child.id(), "started serve daemon");

    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    while tokio::time::Instant::now() < deadline {
        if daemon_alive(paths).await {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    Err(eyre!(
        "serve daemon did not become ready in time — check the log at {}",
        paths.log.display()
    ))
}

/// Persist pid + state once the daemon is listening.
pub fn write_runtime_files(
    paths: &RuntimePaths,
    port: u16,
    bind: &str,
    max_height: u32,
    started_at_unix: u64,
) -> Result<()> {
    paths.ensure_dir()?;
    let pid = std::process::id();
    runtime::write_pid(&paths.pid, pid)?;
    ServeStateFile {
        pid,
        port,
        bind: bind.to_string(),
        max_height,
        started_at_unix,
    }
    .write(&paths.state)?;
    Ok(())
}

pub fn cleanup_runtime(paths: &RuntimePaths) {
    paths.cleanup_stale();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_response_roundtrip() {
        let open = ControlResponse::Open(OpenResponse {
            token: "a".repeat(32),
            play_url: "http://x/s/t/EBOD-391.m3u8".into(),
            meta_url: "http://x/s/t/meta.json".into(),
            meta: SessionMeta {
                code: "EBOD-391".into(),
                dvd_id: Some("EBOD-391".into()),
                title: Some("t".into()),
                jacket_url: None,
                provider: Some("missav".into()),
                master: "https://cdn/m.m3u8".into(),
                variants: vec![],
                max_height: 480,
                expires_at_unix: None,
            },
        });
        let s = serde_json::to_string(&open).unwrap();
        let back: ControlResponse = serde_json::from_str(&s).unwrap();
        match back {
            ControlResponse::Open(r) => assert_eq!(r.token.len(), 32),
            other => panic!("unexpected {other:?}"),
        }
    }
}
