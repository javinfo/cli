# javinfo CLI

Production-oriented Rust CLI for [javinfo](https://javinfo.dev) — API client plus local tools.

Docs: [docs.javinfo.dev](https://docs.javinfo.dev) · API: `https://api.javinfo.dev`

## Requirements

- Rust stable (1.85+ recommended; built with 1.97)

```bash
# if needed
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

## Build

```bash
cargo build --release
# binary: target/release/javinfo
```

## Auth

Get a key (`jvi_…`) from [app.javinfo.dev](https://app.javinfo.dev), then:

```bash
javinfo login
# or non-interactive
javinfo login --api-key jvi_your_key_here
# or
export JAVINFO_API_KEY=jvi_your_key_here
```

Config is stored at **`~/.config/javinfo/config.toml`** (or `$XDG_CONFIG_HOME/javinfo/config.toml`), mode `0600`:

```toml
api_key = "jvi_..."
```

Key resolution order:

1. `JAVINFO_API_KEY` env
2. config file
3. error → run `javinfo login`

Requests send the key as the `x-javinfo-key` header.

## Commands

### `movie`

Look up a title via `/movie`, **pinned to `missav` by default** (HLS streams).

```bash
javinfo movie EBOD-391
javinfo movie SSIS-001 --json
javinfo movie EBOD-391 --provider missav
```

Human output:

```text
EBOD-391  source=missav  …
master   https://surrit.com/…/playlist.m3u8
variant  https://surrit.com/…/1280x720/video.m3u8
…
```

### `login`

Save API key to local config (see Auth above).

### `serve`

LAN HLS re-stream proxy for missav/surrit (still resolves streams by scraping for now). Injects Referer + browser UA, picks a height-capped variant, and rewrites `.jpeg` segments to `.ts` for ffmpeg-based players.

```bash
cargo run -- serve
PORT=8787 MAX_HEIGHT=1080 cargo run -- serve
```

Then open in VLC / mpv:

```text
http://<lan-ip>:8787/<code>/index.m3u8
```

| Flag | Env | Default |
|------|-----|---------|
| `--port` / `-p` | `PORT` | `8787` |
| `--max-height` | `MAX_HEIGHT` | `480` |
| `--bind` | — | `0.0.0.0` |

Global: `-v` / `-vv` for debug/trace logs (`RUST_LOG` also works).

## Layout

```text
src/
  main.rs           # entry, tracing, dispatch
  cli.rs            # clap root + subcommands
  config.rs         # ~/.config/javinfo
  api/              # api.javinfo.dev client
  commands/         # login, movie, serve
  serve/            # HLS proxy domain logic
  util/             # shared helpers
```

Add a future command by: new file under `commands/`, new `Commands` variant in `cli.rs`, dispatch arm in `main.rs`.
