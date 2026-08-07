# AGENTS.md — javinfo CLI

Guidance for AI coding agents working in this repository.

**CLAUDE.md** is a symlink to this file so Claude Code and other tools that load `CLAUDE.md` share the same instructions.

## What this is

Production-oriented **Rust CLI** for [javinfo](https://javinfo.dev): API client + local LAN HLS re-stream tools.

| | |
|---|---|
| Binary | `javinfo` |
| Crate | `javinfo` (`Cargo.toml`) |
| API | `https://api.javinfo.dev` (override via config `base_url`) |
| Docs | [docs.javinfo.dev](https://docs.javinfo.dev) |
| Edition | Rust 2024 |
| Auth header | `x-javinfo-key` |

Human-facing usage lives in [README.md](README.md). Prefer updating README when CLI UX changes; keep this file for architecture, conventions, and agent pitfalls.

## Stack

- **CLI**: clap (derive + env)
- **Async runtime**: tokio
- **HTTP client**: reqwest (rustls, gzip, stream, json)
- **HTTP server** (serve): axum
- **Errors**: color-eyre + thiserror (API layer)
- **Config**: serde + toml under XDG (`directories`)
- **Logging**: tracing + tracing-subscriber (`EnvFilter`; `-v` / `-vv` or `RUST_LOG`)
- **HTML scrape leftovers**: scraper (legacy MissAV extract path — not the primary resolve path)

## Common commands

Run from this repo root.

```bash
cargo build                  # debug binary: target/debug/javinfo
cargo build --release        # target/release/javinfo
cargo run -- <args>          # e.g. cargo run -- movie EBOD-391
cargo check
cargo clippy --all-targets -- -D warnings   # prefer clean clippy when touching code
cargo test
```

There is no workspace — single package, single binary.

## Auth & config

| Source | Priority |
|--------|----------|
| `JAVINFO_API_KEY` env | wins |
| `~/.config/javinfo/config.toml` (`$XDG_CONFIG_HOME/javinfo/…`) | fallback |
| missing | error → user runs `javinfo login` |

```toml
api_key = "jvi_..."
# base_url = "https://api.javinfo.dev"   # optional override

[players]
vlc = "/usr/bin/vlc"
mpv = "/usr/bin/mpv"
```

- Config file is written mode `0600` — do not log or commit API keys.
- `javinfo login` scans PATH for video clients and fills `[players]`.
- Never put real keys in source, tests fixtures, or agent notes committed to git.

## Commands (dispatch)

Entry: `src/main.rs` → `Cli::parse()` → match on `Commands`.

| CLI | Module | Role |
|-----|--------|------|
| `login` | `commands/login.rs` | Save key + optional player scan |
| `movie <code>` | `commands/movie.rs` | API lookup; default provider **`missav`** (HLS streams) |
| `status` | `commands/status.rs` | Auth + players + serve daemon overview |
| `serve` / `serve open` / … | `commands/serve.rs` | Daemon lifecycle + open session |
| `open <code>` | `commands/open.rs` | Alias for `serve open` (auto-start daemon) |

Root clap definitions: `src/cli.rs`. New subcommand checklist:

1. Args struct + `Commands` variant in `cli.rs`
2. `commands/<name>.rs` + re-export in `commands/mod.rs`
3. Match arm in `main.rs`

## Layout

```text
src/
  main.rs           # tracing init, command dispatch
  cli.rs            # clap root + all arg structs
  config.rs         # XDG config load/save, resolve_api_key, base_url
  players.rs        # detect/launch vlc, mpv, …
  api/              # api.javinfo.dev HTTP client + types + errors
    client.rs
    types.rs
    error.rs
  commands/         # thin CLI handlers
    login.rs
    movie.rs
    open.rs
    serve.rs
    status.rs
  serve/            # LAN HLS proxy domain logic
    control.rs      # daemon control (socket / pid / start-stop)
    hls.rs          # playlist rewrite, segment proxy
    router.rs       # axum routes
    runtime.rs      # process lifecycle
    session.rs      # opaque session tokens
    state.rs
    extract.rs      # legacy MissAV HTML extract (dead_code; unused on hot path)
    packer.rs       # packer unpacker (tests / optional scrape fallback)
  util/             # http, net helpers
```

## Architecture notes

### API client

- Resolve titles and streams through **javinfo API**, not by scraping MissAV HTML on the hot path.
- `movie` defaults provider pin to **`missav`** so `result.extra.streams` includes HLS.
- `serve` / `open` also resolve via the API (`missav` streams), then proxy locally.

### LAN HLS serve

- Local daemon re-streams HLS with **opaque session tokens** (codes are not auth).
- Injects Referer + browser UA when fetching upstream; height-caps variants; rewrites `.jpeg` segments to `.ts` for ffmpeg-based players.
- Defaults: port **8787**, max height **1080**, bind `0.0.0.0`.
- Runtime files: `$XDG_RUNTIME_DIR/javinfo/` (fallback `/tmp/javinfo-$UID/`).
- Sessions do not expire by default; `--ttl <hours>` optional on open.

### Legacy code

`serve/extract.rs` and `serve/packer.rs` are retained but marked unused / test-oriented. Prefer API resolve; do not revive scrape as the primary path without an explicit product decision.

## Coding conventions

- Match existing style: modules over mega-files, clap derive for CLI, `color_eyre::Result` at boundaries.
- Prefer `tracing::{info,debug,warn,error}` over `println!` for operational logs; human-facing command output can still print to stdout.
- Keep API types in `api/types.rs` aligned with real responses — verify against docs or a live call when fields change.
- Release profile already uses LTO + strip; no need to reconfigure unless asked.
- Edition is **2024** — use current Rust idioms; don't force 2018/2021 patterns.

## Safety / product constraints

- This CLI talks to adult-content metadata/stream APIs. Keep output professional (dev tool tone).
- Do not hardcode or commit API keys, tokens, or private stream URLs into the repo.
- Do not expand scope into unrelated monorepo packages (`../core`, `../web`, etc.) unless the user asks.

## Releases / distribution

- **Primary ship path:** GitHub Releases with prebuilt binaries (not crates.io unless asked).
- Workflow: [`.github/workflows/release.yml`](.github/workflows/release.yml) — triggers on tags `v*`.
- Tag **must** match `Cargo.toml` `version` (tag `v0.1.0` ↔ version `0.1.0`); the job fails otherwise.
- Assets: `javinfo-<version>-<rust-target>.tar.gz` + `sha256sums.txt`.
- Targets (native runners only; aws-lc-sys): Linux gnu x86_64 + arm64, macOS arm64.
- No Intel macOS prebuild (`macos-13` retired). No Windows prebuild until serve control is ported off Unix sockets.
- Release profile already LTO + strip — do not weaken for “smaller CI time” without an explicit ask.
- Installer: [`install.sh`](install.sh) at repo root — detect OS/arch, download matching asset, verify `sha256sums.txt`, install to `INSTALL_DIR` (default `~/.local/bin`). Intended to be served at `https://javinfo.dev/install.sh` (hosting is outside this repo).
- Do not bake API keys or private stream URLs into release artifacts.

## Sibling javinfo repos (context only)

Parent monorepo-style layout under `~/Work/javinfo/`:

| Path | Role |
|------|------|
| `core/` | Main API + web control plane |
| `web/` | Marketing site |
| `docs/` | docs.javinfo.dev |
| `cli/` | **this repo** |
| `mcp/` | MCP server |

When API contract questions arise, check docs.javinfo.dev or `core` — don't invent endpoints.
