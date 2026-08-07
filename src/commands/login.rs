use std::io::{self, Write};

use color_eyre::eyre::{bail, Result};
use tracing::info;

use crate::cli::LoginArgs;
use crate::config::Config;
use crate::players;

pub fn run(args: LoginArgs) -> Result<()> {
    let key = match args.api_key {
        Some(k) => k,
        None => {
            if let Ok(env_key) = std::env::var("JAVINFO_API_KEY") {
                let env_key = env_key.trim().to_string();
                if !env_key.is_empty() {
                    env_key
                } else {
                    prompt_api_key()?
                }
            } else {
                prompt_api_key()?
            }
        }
    };

    let key = key.trim().to_string();
    if key.is_empty() {
        bail!("API key cannot be empty — paste a key from https://app.javinfo.dev");
    }
    if !key.starts_with("jvi_") {
        eprintln!("warning: keys from app.javinfo.dev usually start with `jvi_`");
    }

    let mut cfg = Config::load().unwrap_or_default();
    cfg.api_key = Some(key);

    if !args.no_scan_players {
        let found = players::discover();
        cfg.players = found;
    }

    let path = cfg.save()?;

    println!("Saved API key to {}", path.display());
    if args.no_scan_players {
        if cfg.players.is_empty() {
            println!("players  (unchanged, none configured)");
        } else {
            println!("players  (unchanged)");
            for (id, exe) in &cfg.players {
                println!("  {id:<10} {exe}");
            }
        }
    } else if cfg.players.is_empty() {
        println!(
            "players  none found on PATH (install vlc/mpv for `javinfo open --with …`)"
        );
        println!(
            "         known ids: {}",
            players::known_ids().join(", ")
        );
    } else {
        println!("players  (for `javinfo open --with <id>`)");
        for (id, exe) in &cfg.players {
            println!("  {id:<10} {exe}");
        }
    }
    info!(path = %path.display(), players = cfg.players.len(), "config written");
    Ok(())
}

fn prompt_api_key() -> Result<String> {
    eprint!("javinfo API key (jvi_…): ");
    io::stderr().flush()?;

    // Prefer hidden input when stdin is a TTY.
    match rpassword::read_password() {
        Ok(k) => Ok(k),
        Err(_) => {
            // Non-TTY / broken term: fall back to visible line.
            let mut line = String::new();
            io::stdin().read_line(&mut line)?;
            Ok(line)
        }
    }
}
