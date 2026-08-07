use crate::cli::ServeArgs;
use crate::serve::router;
use crate::serve::state::AppState;
use crate::util::http::build_client;
use crate::util::net::lan_ip;
use color_eyre::eyre::{Result, WrapErr};
use tracing::info;

pub async fn run(args: ServeArgs) -> Result<()> {
    let client = build_client()?;
    let state = AppState::new(client, args.max_height);
    let app = router::router(state);

    let addr = format!("{}:{}", args.bind, args.port);
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .wrap_err_with(|| format!("failed to bind {addr}"))?;

    let host = lan_ip();
    println!("serve  http://{host}:{}/{{code}}/index.m3u8", args.port);
    info!(
        bind = %addr,
        max_height = args.max_height,
        "HLS re-stream proxy listening"
    );

    axum::serve(listener, app)
        .await
        .wrap_err("server error")?;
    Ok(())
}
