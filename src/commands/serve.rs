use std::time::Duration;

use color_eyre::eyre::{bail, Result, WrapErr};
use tracing::info;

use crate::api::JavinfoClient;
use crate::cli::{OpenArgs, ServeArgs, ServeCommand};
use crate::config::Config;
use crate::players;
use crate::serve::control::{self, ControlRequest};
use crate::serve::router;
use crate::serve::runtime::{self, RuntimePaths};
use crate::serve::state::AppState;
use crate::util::http::build_client;
use crate::util::net::lan_ip;

/// `open` asks only the providers that return HLS, in this order. missav comes
/// first: it carries nearly everything and its links are CDN playlists, while
/// sextb is thin cover and half its links need an embed hop (`serve/flavor.rs`).
const OPEN_PROVIDERS: [&str; 2] = ["missav", "sextb"];

pub async fn run(args: ServeArgs) -> Result<()> {
    runtime::require_unix_control()?;

    match args.command {
        Some(ServeCommand::Open(mut open)) => {
            // Nested `serve open` inherits daemon auto-start flags from `serve`.
            open.port = args.port;
            open.bind = args.bind;
            open.daemon_max_height = args.max_height;
            run_open(open).await
        }
        Some(ServeCommand::Start) => run_start(args.port, &args.bind, args.max_height).await,
        Some(ServeCommand::Status) => run_status().await,
        Some(ServeCommand::Stop) => run_stop().await,
        None if args.daemon => run_start(args.port, &args.bind, args.max_height).await,
        None if args.background_worker => {
            run_daemon(args.port, args.bind, args.max_height, true).await
        }
        None => run_daemon(args.port, args.bind, args.max_height, false).await,
    }
}

pub async fn run_open(args: OpenArgs) -> Result<()> {
    runtime::require_unix_control()?;

    let code = args.code.trim();
    if code.is_empty() {
        bail!("no DVD code given — example: `javinfo open SSIS-001`");
    }

    // Bare `--with` (no player name): list configured clients and exit.
    if let Some(ref name) = args.with_player
        && name.trim().is_empty()
    {
        let cfg = Config::load().unwrap_or_default();
        println!("{}", players::format_available(&cfg.players));
        return Ok(());
    }

    // Resolve via API first so failures never surface inside the player. A
    // provider that misses is only fatal once every one of them has missed.
    let client = JavinfoClient::from_config()?;
    let providers: Vec<&str> = match args.provider.as_deref().map(str::trim) {
        Some(name) if !name.is_empty() => vec![name],
        _ => OPEN_PROVIDERS.to_vec(),
    };
    let mut resolved = None;
    for provider in providers.iter().copied() {
        info!(code, provider, "resolve movie for session");
        let streams = match client.movie(code, Some(provider)).await {
            Ok(resp) => resp
                .result
                .and_then(|result| {
                    let streams = result.extra.as_ref().and_then(|e| e.streams.clone())?;
                    Some((result, streams))
                })
                .filter(|(_, streams)| !streams.master.trim().is_empty()),
            Err(e) => {
                info!(code, provider, "provider did not resolve: {e}");
                None
            }
        };
        if let Some((result, streams)) = streams {
            resolved = Some((provider, result, streams));
            break;
        }
    }

    let Some((provider, result, streams)) = resolved else {
        // A pinned provider missing a code is the ordinary case — missav carries
        // nearly everything sextb does — so point at the flag that caused it
        // rather than repeating the API's own `--providers` wording.
        if let Some(pinned) = args.provider.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let rest: Vec<&str> = OPEN_PROVIDERS
                .iter()
                .copied()
                .filter(|p| *p != pinned)
                .collect();
            bail!(
                "no {pinned} match for `{code}` — drop `--provider` to try {}, or `javinfo movie {code}` for metadata",
                rest.join(" then ")
            );
        }
        bail!(
            "no HLS streams for `{code}` on {} — try another code or `javinfo movie {code}` for metadata",
            providers.join(" or ")
        );
    };

    let paths = RuntimePaths::resolve()?;
    if !control::daemon_alive(&paths).await {
        if args.no_start {
            bail!(
                "serve daemon is not running — start it with `javinfo serve`, or drop `--no-start` so open can start it"
            );
        }
        info!("daemon not running; starting");
        control::ensure_daemon(
            &paths,
            args.port,
            &args.bind,
            args.daemon_max_height,
        )
        .await?;
    }

    let dvd_id = result.dvd_id.clone();
    let title = result
        .title_en
        .clone()
        .or_else(|| result.title_ja.clone());
    let jacket_url = result.jacket_full_url.clone();

    let open_req = ControlRequest::Open {
        code: code.to_string(),
        dvd_id: dvd_id.clone(),
        title: title.clone(),
        jacket_url: jacket_url.clone(),
        provider: Some(provider.to_string()),
        master: streams.master.clone(),
        variants: streams.variants.clone(),
        max_height: args.max_height,
        ttl_hours: args.ttl_hours,
    };

    let opened = control::rpc_open(&paths.sock, open_req).await?;

    if args.json {
        println!("{}", serde_json::to_string_pretty(&opened)?);
    } else {
        let label = dvd_id.as_deref().unwrap_or(code);
        match title.as_deref().filter(|t| !t.is_empty()) {
            Some(t) => println!("{label}  {t}"),
            None => println!("{label}"),
        }
        println!("play   {}", opened.play_url);
        println!("meta   {}", opened.meta_url);
        if let Some(poster) = jacket_url.as_deref().filter(|u| !u.is_empty()) {
            println!("poster {poster}");
        }
        if let Some(h) = args.ttl_hours {
            println!("ttl    {h}h");
        }
    }

    if let Some(ref name) = args.with_player {
        let cfg = Config::load().unwrap_or_default();
        let exe = players::resolve(&cfg.players, name)?;
        players::launch(&exe, &opened.play_url)?;
        if !args.json {
            println!("with   {} ({})", name, exe.display());
        }
        info!(player = %name, path = %exe.display(), "launched player");
    }

    Ok(())
}

async fn run_start(port: u16, bind: &str, max_height: u32) -> Result<()> {
    let paths = RuntimePaths::resolve()?;
    if control::daemon_alive(&paths).await {
        let st = control::rpc_status(&paths.sock).await?;
        println!(
            "already running  pid={}  {}  sessions={}",
            st.pid, st.lan_base, st.sessions
        );
        return Ok(());
    }
    control::ensure_daemon(&paths, port, bind, max_height).await?;
    let st = control::rpc_status(&paths.sock).await?;
    println!(
        "started  pid={}  {}  (open sessions with `javinfo open <code>`)",
        st.pid, st.lan_base
    );
    Ok(())
}

async fn run_status() -> Result<()> {
    let paths = RuntimePaths::resolve()?;
    if !control::daemon_alive(&paths).await {
        bail!("serve daemon is not running — start with `javinfo serve` or `javinfo serve start`");
    }
    let st = control::rpc_status(&paths.sock).await?;
    println!("pid       {}", st.pid);
    println!("listen    {}:{}", st.bind, st.port);
    println!("lan       {}", st.lan_base);
    println!("max_h     {}", st.max_height);
    println!("sessions  {}", st.sessions);
    println!("started   {}", st.started_at_unix);
    if paths.log.exists() {
        println!("log       {}", paths.log.display());
    }
    Ok(())
}

async fn run_stop() -> Result<()> {
    let paths = RuntimePaths::resolve()?;
    if !control::daemon_alive(&paths).await {
        paths.cleanup_stale();
        println!("serve daemon is not running");
        return Ok(());
    }
    control::rpc_stop(&paths.sock).await?;
    // Give the worker a moment to exit and clean up.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while tokio::time::Instant::now() < deadline {
        if !control::daemon_alive(&paths).await {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    paths.cleanup_stale();
    println!("stopped");
    Ok(())
}

async fn run_daemon(port: u16, bind: String, max_height: u32, background_worker: bool) -> Result<()> {
    let paths = RuntimePaths::resolve()?;
    paths.ensure_dir()?;

    // If another daemon is healthy, refuse to double-bind.
    if control::daemon_alive(&paths).await {
        bail!(
            "serve daemon is already running — stop it with `javinfo serve stop` (pid file {})",
            paths.pid.display()
        );
    }
    paths.cleanup_stale();

    let client = build_client()?;
    let state = AppState::new(client, max_height, port, bind.clone());
    let app = router::router(state.clone());

    let addr = format!("{bind}:{port}");
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .wrap_err_with(|| {
            format!(
                "could not listen on {addr} — is the port free, or is another serve still running?"
            )
        })?;

    let started_at_unix = runtime::unix_now();
    control::write_runtime_files(&paths, port, &bind, max_height, started_at_unix)?;

    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let control_state = state.clone();
    let control_paths = paths.clone();
    let control_shutdown_tx = shutdown_tx.clone();
    let control_handle = tokio::spawn(async move {
        if let Err(e) = control::run_control_server(
            control_paths,
            control_state,
            started_at_unix,
            shutdown_rx,
            control_shutdown_tx,
        )
        .await
        {
            tracing::error!("control server exited: {e:#}");
        }
    });

    let host = lan_ip();
    if !background_worker {
        println!("serve  http://{host}:{port}/s/{{token}}/{{code}}.m3u8");
        println!("open   javinfo open <code>");
    }
    info!(
        bind = %addr,
        max_height,
        background_worker,
        "HLS session proxy listening"
    );

    let mut http_shutdown_rx = shutdown_tx.subscribe();
    let serve = axum::serve(listener, app).with_graceful_shutdown(async move {
        loop {
            if *http_shutdown_rx.borrow() {
                break;
            }
            if http_shutdown_rx.changed().await.is_err() {
                break;
            }
        }
    });

    let result = serve.await.wrap_err("serve HTTP server stopped unexpectedly");

    let _ = shutdown_tx.send(true);
    let _ = control_handle.await;
    control::cleanup_runtime(&paths);

    result?;
    Ok(())
}
