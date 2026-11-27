//! Aggregate local status: API auth, players, serve daemon.

use color_eyre::eyre::Result;
use serde::Serialize;

use crate::api::{JavinfoClient, ProfileResponse};
use crate::cli::StatusArgs;
use crate::config::Config;
use crate::players;
use crate::serve::control;
use crate::serve::runtime::RuntimePaths;

const UNITS_PER_USD: f64 = 1_000_000.0;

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
    #[serde(skip_serializing_if = "Option::is_none")]
    profile: Option<ProfileStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    profile_error: Option<String>,
}

#[derive(Debug, Serialize)]
struct ProfileStatus {
    /// Remaining balance in micro-USD (`1_000_000` = `$1.00`).
    balance: i64,
    balance_usd: String,
    has_paid: bool,
    rpm: u32,
}

impl From<ProfileResponse> for ProfileStatus {
    fn from(p: ProfileResponse) -> Self {
        Self {
            balance_usd: format_balance_usd(p.balance),
            balance: p.balance,
            has_paid: p.has_paid,
            rpm: p.rpm,
        }
    }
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

    let players = players_status(&cfg);
    let (auth, serve) = tokio::join!(auth_status(&cfg, config_path), serve_status());
    let serve = serve?;

    Ok(StatusReport {
        auth,
        players,
        serve,
    })
}

async fn auth_status(cfg: &Config, config_path: String) -> AuthStatus {
    let base_url = cfg.base_url();

    // Prefer reporting where the active key would come from (env wins).
    let resolved = std::env::var("JAVINFO_API_KEY")
        .ok()
        .and_then(|k| {
            let trimmed = k.trim();
            (!trimmed.is_empty()).then(|| ("env", trimmed.to_string()))
        })
        .or_else(|| {
            cfg.api_key
                .as_deref()
                .map(str::trim)
                .filter(|k| !k.is_empty())
                .map(|k| ("config", k.to_string()))
        });

    let Some((source, key)) = resolved else {
        return AuthStatus {
            configured: false,
            source: None,
            key_preview: None,
            config_path,
            base_url,
            profile: None,
            profile_error: None,
        };
    };

    let key_preview = Some(mask_key(&key));
    let (profile, profile_error) = match fetch_profile(&base_url, &key).await {
        Ok(p) => (Some(ProfileStatus::from(p)), None),
        Err(err) => (None, Some(err)),
    };

    AuthStatus {
        configured: true,
        source: Some(source),
        key_preview,
        config_path,
        base_url,
        profile,
        profile_error,
    }
}

async fn fetch_profile(base_url: &str, api_key: &str) -> std::result::Result<ProfileResponse, String> {
    let client = JavinfoClient::new(base_url, api_key).map_err(|e| e.to_string())?;
    client.profile().await.map_err(|e| e.to_string())
}

fn format_balance_usd(units: i64) -> String {
    let usd = units as f64 / UNITS_PER_USD;
    if usd < 0.0 {
        format!("-${:.4}", -usd)
    } else {
        format!("${usd:.4}")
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
    if let Some(p) = &r.auth.profile {
        let tier = if p.has_paid { "paid" } else { "free" };
        println!("  balance   {}", p.balance_usd);
        println!("  tier      {tier} ({} rpm)", p.rpm);
    } else if let Some(err) = &r.auth.profile_error {
        println!("  profile   unavailable ({err})");
    }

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

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::{HeaderMap, StatusCode};
    use axum::routing::get;
    use axum::Router;
    use tokio::net::TcpListener;

    #[test]
    fn formats_micro_usd_balance() {
        assert_eq!(format_balance_usd(0), "$0.0000");
        assert_eq!(format_balance_usd(20_000), "$0.0200");
        assert_eq!(format_balance_usd(1_099_200), "$1.0992");
        assert_eq!(format_balance_usd(-5_000), "-$0.0050");
    }

    #[tokio::test]
    async fn fetches_profile_and_handles_unauthorized() {
        let app = Router::new().route(
            "/profile",
            get(|headers: HeaderMap| async move {
                match headers.get("x-javinfo-key").and_then(|v| v.to_str().ok()) {
                    Some("jvi_good") => (
                        StatusCode::OK,
                        r#"{"balance":1099200,"hasPaid":true,"rpm":60}"#,
                    ),
                    _ => (
                        StatusCode::UNAUTHORIZED,
                        r#"{"code":"UNAUTHORIZED","message":"invalid key"}"#,
                    ),
                }
            }),
        );

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let base = format!("http://{addr}");

        let ok = fetch_profile(&base, "jvi_good").await.unwrap();
        let status = ProfileStatus::from(ok);
        assert_eq!(status.balance, 1_099_200);
        assert_eq!(status.balance_usd, "$1.0992");
        assert!(status.has_paid);
        assert_eq!(status.rpm, 60);

        let err = fetch_profile(&base, "jvi_bad").await.unwrap_err();
        assert!(err.contains("missing or invalid API key"), "{err}");
    }
}
