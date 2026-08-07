//! Aggregate local status: API auth, players, serve daemon.

use color_eyre::eyre::Result;
use serde::Serialize;

use crate::cli::StatusArgs;
use crate::config::Config;
use crate::players;
use crate::serve::control;
use crate::serve::runtime::RuntimePaths;

#[derive(Debug, Serialize)]
struct StatusReport {
    auth: AuthStatus,
    players: PlayersStatus,
    serve: ServeStatus,
}

#[derive(Debug, Serialize)]
struct AuthStatus {
    configured: bool,
    /// Where the key came from when configured.
    source: Option<&'static str>,
    /// Masked key preview (never full secret).
    key_preview: Option<String>,
    config_path: String,
    base_url: String,
}

#[derive(Debug, Serialize)]
struct PlayersStatus {
    count: usize,
    /// id → path from config `[players]`.
    configured: Vec<PlayerEntry>,
    note: Option<String>,
}

#[derive(Debug, Serialize)]
struct PlayerEntry {
    id: String,
    path: String,
    exists: bool,
}

#[derive(Debug, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum ServeStatus {
    Running {
        pid: u32,
        port: u16,
        bind: String,
        lan_base: String,
        max_height: u32,
        sessions: usize,
        started_at_unix: u64,
        log: Option<String>,
    },
    NotRunning {
        runtime_dir: String,
    },
}

pub async fn run(args: StatusArgs) -> Result<()> {
    let report = collect().await?;

    if args.json {
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }

    print_human(&report);
    Ok(())
}

async fn collect() -> Result<StatusReport> {
    let cfg = Config::load().unwrap_or_default();
    let config_path = Config::config_path()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "(unknown)".into());

    let auth = auth_status(&cfg, config_path);
    let players = players_status(&cfg);
    let serve = serve_status().await?;

    Ok(StatusReport {
        auth,
        players,
        serve,
    })
}

fn auth_status(cfg: &Config, config_path: String) -> AuthStatus {
    let base_url = cfg.base_url();

    // Prefer reporting where the active key would come from (env wins).
    if let Ok(key) = std::env::var("JAVINFO_API_KEY") {
        let key = key.trim();
        if !key.is_empty() {
            return AuthStatus {
                configured: true,
                source: Some("env"),
                key_preview: Some(mask_key(key)),
                config_path,
                base_url,
            };
        }
    }

    match cfg.api_key.as_deref().map(str::trim).filter(|k| !k.is_empty()) {
        Some(key) => AuthStatus {
            configured: true,
            source: Some("config"),
            key_preview: Some(mask_key(key)),
            config_path,
            base_url,
        },
        None => AuthStatus {
            configured: false,
            source: None,
            key_preview: None,
            config_path,
            base_url,
        },
    }
}

fn mask_key(key: &str) -> String {
    // Show prefix so the user can tell keys apart without leaking the secret.
    const KEEP: usize = 8;
    if key.len() <= KEEP {
        return format!("{key}…");
    }
    format!("{}…", &key[..KEEP])
}

fn players_status(cfg: &Config) -> PlayersStatus {
    let configured: Vec<PlayerEntry> = cfg
        .players
        .iter()
        .map(|(id, path)| PlayerEntry {
            id: id.clone(),
            path: path.clone(),
            exists: std::path::Path::new(path).is_file(),
        })
        .collect();

    let note = if configured.is_empty() {
        Some(format!(
            "none configured — run `javinfo login` to scan PATH (known: {})",
            players::known_ids().join(", ")
        ))
    } else {
        None
    };

    PlayersStatus {
        count: configured.len(),
        configured,
        note,
    }
}

async fn serve_status() -> Result<ServeStatus> {
    let paths = RuntimePaths::resolve()?;
    if !control::daemon_alive(&paths).await {
        return Ok(ServeStatus::NotRunning {
            runtime_dir: paths.dir.display().to_string(),
        });
    }

    let st = control::rpc_status(&paths.sock).await?;
    Ok(ServeStatus::Running {
        pid: st.pid,
        port: st.port,
        bind: st.bind,
        lan_base: st.lan_base,
        max_height: st.max_height,
        sessions: st.sessions,
        started_at_unix: st.started_at_unix,
        log: paths
            .log
            .exists()
            .then(|| paths.log.display().to_string()),
    })
}

fn print_human(r: &StatusReport) {
    println!("auth");
    if r.auth.configured {
        let source = r.auth.source.unwrap_or("?");
        let preview = r.auth.key_preview.as_deref().unwrap_or("?");
        println!("  key       set ({source}: {preview})");
    } else {
        println!("  key       not set — run `javinfo login` or set JAVINFO_API_KEY");
    }
    println!("  config    {}", r.auth.config_path);
    println!("  base_url  {}", r.auth.base_url);

    println!();
    println!("players");
    if r.players.configured.is_empty() {
        if let Some(note) = &r.players.note {
            println!("  {note}");
        }
    } else {
        for p in &r.players.configured {
            let mark = if p.exists { "" } else { "  (missing)" };
            println!("  {:<10} {}{mark}", p.id, p.path);
        }
        println!("  use: javinfo open <code> --with <player>");
    }

    println!();
    println!("serve");
    match &r.serve {
        ServeStatus::Running {
            pid,
            port,
            bind,
            lan_base,
            max_height,
            sessions,
            started_at_unix,
            log,
        } => {
            println!("  status    running");
            println!("  pid       {pid}");
            println!("  listen    {bind}:{port}");
            println!("  lan       {lan_base}");
            println!("  max_h     {max_height}");
            println!("  sessions  {sessions}");
            println!("  started   {started_at_unix}");
            if let Some(log) = log {
                println!("  log       {log}");
            }
        }
        ServeStatus::NotRunning { runtime_dir } => {
            println!("  status    not running");
            println!("  runtime   {runtime_dir}");
            println!("  start:    javinfo serve start");
        }
    }
}
