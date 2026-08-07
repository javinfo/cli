# javinfo CLI

Production-oriented Rust CLI for [javinfo](https://javinfo.dev) — API client plus local tools.

Docs: [docs.javinfo.dev](https://docs.javinfo.dev) · API: `https://api.javinfo.dev`

AI / coding agents: see [AGENTS.md](AGENTS.md) (`CLAUDE.md` links to the same file).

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

### Install on `$PATH`

```bash
# installs to ~/.cargo/bin/javinfo (re-run with --force to update)
cargo install --path . --force
```

Ensure Cargo’s bin dir is on your `PATH`:

```bash
# usually already set if you used rustup; otherwise:
export PATH="$HOME/.cargo/bin:$PATH"
# or: source "$HOME/.cargo/env"
```

Then `javinfo --version` should work from any directory. Without installing, run the release binary directly: `./target/release/javinfo …` or `cargo run --release -- …`.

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
# base_url = "https://api.javinfo.dev"   # optional override

[players]
vlc = "/usr/bin/vlc"
mpv = "/usr/bin/mpv"
```

`javinfo login` also scans `PATH` for video clients (`vlc`, `mpv`, `ffplay`, `iina`, `celluloid`, `smplayer`) and writes absolute paths under `[players]`. Use `--no-scan-players` to leave that table unchanged.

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

Save API key to local config and scan `PATH` for video clients (see Auth above).

### `status`

Local overview: API key (source + masked preview), configured players, and serve daemon.

```bash
javinfo status
javinfo status --json
```

Does not call the API or print the full key. Daemon section is non-fatal when the process is down (unlike `javinfo serve status`, which errors if nothing is running).

### `serve` / `open`

LAN HLS re-stream **daemon** with **opaque session tokens**. Resolve goes through the javinfo API (`missav` streams); the proxy injects Referer + browser UA, picks a height-capped variant, and rewrites `.jpeg` segments to `.ts` for ffmpeg-based players.

```bash
# One-shot: auto-starts the daemon if needed, prints a play URL
javinfo open EBOD-391
javinfo open EBOD-391 --with vlc             # launch configured player
javinfo open EBOD-391 --with mpv
javinfo serve open EBOD-391 --ttl 2          # optional TTL (hours)
javinfo open EBOD-391 --json                 # machine-readable

# Daemon lifecycle
javinfo serve                # foreground (logs to terminal)
javinfo serve --daemon       # or: javinfo serve start
javinfo serve status
javinfo serve stop
```

Example `open` output:

```text
EBOD-391  …
play   http://<lan-ip>:8787/s/<token>/EBOD-391.m3u8
meta   http://<lan-ip>:8787/s/<token>/meta.json
poster https://…
with   vlc (/usr/bin/vlc)
```

`--with` uses paths from `[players]` in config (filled by `login`); falls back to `PATH` if the entry is missing/stale. You can also pass an absolute binary path. The playlist path ends with `{code}.m3u8` so players show the DVD code as the media title. Sessions do not expire by default; pass `--ttl <hours>` to override. Codes are no longer accepted as auth — only tokens issued by `open`.

| Flag | Env | Default |
|------|-----|---------|
| `--port` / `-p` | `PORT` | `8787` |
| `--max-height` | `MAX_HEIGHT` | `1080` |
| `--bind` | — | `0.0.0.0` |
| `--ttl` (`open`) | — | none (no expiry) |
| `--with` (`open`) | — | print URL only |
| `--no-start` (`open`) | — | auto-start daemon |

Runtime files (socket / pid / log): `$XDG_RUNTIME_DIR/javinfo/` (fallback `/tmp/javinfo-$UID/`).

Global: `-v` / `-vv` for debug/trace logs (`RUST_LOG` also works).

## Layout

```text
src/
  main.rs           # entry, tracing, dispatch
  cli.rs            # clap root + subcommands
  config.rs         # ~/.config/javinfo
  players.rs        # detect/launch vlc, mpv, …
  api/              # api.javinfo.dev client
  commands/         # login, movie, open, serve, status
  serve/            # HLS proxy domain logic
  util/             # shared helpers
```

Add a future command by: new file under `commands/`, new `Commands` variant in `cli.rs`, dispatch arm in `main.rs`.

Agent-oriented architecture notes and conventions: [AGENTS.md](AGENTS.md).
