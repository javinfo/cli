use std::io::{self, Write};

use color_eyre::eyre::{bail, Result};
use tracing::info;

use crate::cli::LoginArgs;
use crate::config::Config;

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
        bail!("API key cannot be empty");
    }
    if !key.starts_with("jvi_") {
        eprintln!("warning: keys from app.javinfo.dev usually start with `jvi_`");
    }

    let mut cfg = Config::load().unwrap_or_default();
    cfg.api_key = Some(key);
    let path = cfg.save()?;

    println!("Saved API key to {}", path.display());
    info!(path = %path.display(), "config written");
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
