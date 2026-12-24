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
- **HTTP client**: reqwest (rustls, gzip, stream, json, **http2**)
- **HTTP server** (serve): axum
- **Errors**: color-eyre + thiserror (API layer)
- **Config**: serde + toml under XDG (`directories`)
- **Logging**: tracing + tracing-subscriber (`EnvFilter`; `-v` / `-vv` or `RUST_LOG`)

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
| `movie <code>` | `commands/movie.rs` | API lookup; no pin by default; optional `--providers` |
| `query` (`search`) | `commands/query.rs` | Multi-result search / filter browse (`POST /query`) |
| `random` | `commands/random.rs` | Random full movie records (`GET /random`) |
| `idols` / `idol <id>` | `commands/idols.rs` | Performer search (`POST /idols`) and bio (`GET /idols/{id}`) |
| `discover` | `commands/discover.rs` | 13 discovery subcommands + `suggestion` alias (`/discover/*`) |
| `resolve` | `commands/resolve.rs` | 5 resolve subcommands + `lookup` alias (`/resolve/*`) |
| `analytics` | `commands/analytics.rs` | 6 analytics subcommands: `idol {stats,ohlc,costars,timeline}`, `leaderboard`, `market` |
| `vision` | `commands/vision.rs` | 4 vision subcommands: `image`, `clip`, `frame`, `feedback` |
| `stats` | `commands/stats.rs` | Unauthenticated counts (`GET /stats`) / `--health` (`GET /status.json`) |
| `status` | `commands/status.rs` | Auth (+ `/profile` balance/tier/RPM) + players + serve daemon overview |
| `download` (`dl`) | `commands/download.rs` | Download HLS stream to MP4/MKV + cover + NFO (builtin progress bar or aria2c + proxy) |
| `nfo` | `commands/nfo.rs` | Scan videos → `/movie` → NFO + artwork (+ optional `--write`) |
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
    types_analytics.rs
    types_catalog.rs
    types_discover.rs
    types_public.rs
    types_resolve.rs
    types_vision.rs
    error.rs
  commands/         # thin CLI handlers
    analytics.rs
    discover.rs
    download.rs
    idols.rs
    login.rs
    movie.rs
    nfo.rs
    open.rs
    query.rs
    random.rs
    resolve.rs
    serve.rs
    stats.rs
    status.rs
    vision.rs
  download/         # HLS stream downloader (builtin + aria2c relay + ffmpeg mux)
    mod.rs
    resolve.rs
    http.rs
    builtin.rs
    aria2c.rs
    mux.rs
  nfo/              # library NFO + artwork
    run.rs          # concurrent scan pipeline
    write.rs        # Kodi movie XML
    layout.rs       # sidecar / --write paths
    code.rs         # DVD-id parse
  serve/            # LAN HLS proxy domain logic
    control.rs      # daemon control (socket / pid / start-stop)
    embed.rs        # shared 2-step F4Stream + legacy .m3u8 embed resolver
    flavor.rs       # upstream host detection, header scoping, Surrit host state
    hls.rs          # playlist rewrite, segment proxy
    router.rs       # axum routes
    runtime.rs      # process lifecycle
    session.rs      # opaque session tokens
    state.rs
  util/             # http, net helpers
```

## Architecture notes

### API client

- Resolve titles and streams through the **javinfo API** only (no HTML scrape path).
- Default waterfall has **10 providers** (`ALL_PROVIDERS` in `api/types.rs`): **`fanza` → `dmm` → `javdatabase` → `sextb` → `javlibrary` → `javbus` → `javdb` → `missav` → `dti` → `javarch`**.
  - `javbus` and `missav` return `downloadLinks` magnets alongside `javdb`.
  - `javlibrary` provides ratings; `dti` covers uncensored releases; `javarch` covers FC2-PPV.
- `movie` does **not** pin providers (API waterfall). Optional `--providers missav` / `fanza,missav`.
- `nfo` pins **`fanza,dmm`** by default (rich metadata). `--write torrent` forces **`javdb`**. `--provider` overrides (warns if not the default; accepts any of the 10 providers including `javbus`, `dti`, `javarch`).
- `serve` / `open` ask only the HLS providers, **`missav` then `sextb`** (`commands/serve.rs`), and proxy locally. A provider that misses is not fatal until all of them have; sextb covers roughly one title in ten, so missav stays first.
- Public endpoints (`stats`, `vision frame`) use `JavinfoClient::public_from_config()` so no API key is required.
- [App attribution](https://docs.javinfo.dev/docs/attribution) headers are sent as reqwest default headers in `api/client.rs` (`HTTP-Referer` = repo URL, `x-javinfo-title`, `x-javinfo-categories`). `javinfo.dev` is excluded from rankings, so the referer must stay the GitHub repo.

### LAN HLS serve

- Local daemon re-streams HLS with **opaque session tokens** (codes are not auth).
- Sends player-shaped headers when fetching upstream with per-hop redirect header scoping (`util/http.rs` uses `.referer(false)` + manual bounded redirect loop): `surrit.com` / `c.surrit.com` receive MissAV `Referer` + `Origin`, `f4splay.vip` / `*.f4splay.vip` / `f4s.top` / `*.f4s.top` receive F4Stream `Referer` + `Origin`, and all other hosts (including `f4scdn.com`) receive neither (`Flavor::headers_for` + `util/http.rs::media_request`). Height-caps variants with `BANDWIDTH` descending tie-breaking; rejects fMP4 (`#EXT-X-MAP:`) and encrypted (`#EXT-X-KEY` with `METHOD != NONE`) playlists; preserves `.jpg` vs `.jpeg` segment extensions (`detect_missav_seg_ext`); retries transient `sextb` failures.
- Bare `surrit.com` is backed by an Alibaba Cloud OSS bucket answering cache misses with `403 BucketPunish` (`x-oss-ec: 0003-00000908`) or `AccessDenied`, while MissAV migrates titles onto `c.surrit.com`. `Flavor::master_candidates` tries `c.surrit.com` before bare `surrit.com`, and `SurritHostState` switches adaptively per title/session: flips onto `c.surrit.com` after **4 bare hard `403`s** (`BucketPunish` / `AccessDenied`), and on any `429` from `c.surrit.com` immediately reverts and permanently locks `c.surrit.com` off. When a title stays on bare `surrit.com`, `segment()` falls back per segment across the other variant directories (`alt_bases`) on `403`/`404` and bridges up to 3 consecutive all-variant `BucketPunish`/`AccessDenied` holes with a 188-byte MPEG-TS null packet (`TS_NULL_PACKET`) so VLC does not abort playback or seeking.
- **2-segment canary probe (`download::resolve::canary_probe`):** shared by both `serve` and `download`. For playlists with `>= 6` segments, probes `N/2` and `N-1` with `Range: bytes=0-65535` to skip variants whose playlists are cached while origin segments are dead (falling back to the first canary-failed variant only if every variant fails).
- **Do not drop reqwest's `http2` feature.** Without it every upstream fetch goes out as HTTP/1.1, where hyper writes header names lowercase with `host` last; missav's Cloudflare answers that shape with `403` on every request, playlists and segments alike. Over h2 the same request passes. Symptom is a blanket `upstream returned 403 Forbidden` that curl cannot reproduce.
- `sextb` serves durable F4Stream embed URLs (`f4scdn.com/e/<id>` → `301` → `f4splay.vip/e/<id>`). Shared `serve::embed::resolve_master_playlist` (used by both `serve` and `download`) extracts `data-api` (or `data-video-id` fallback), calls `/api/play/<uuid>?ab=0&sb=1&r=https%3A%2F%2Fsextb.net%2F`, fetches signed `src` (falling back to `/v/<token>` `302`), and preserves legacy `.m3u8` `embedded_playlist` fallback. `serve` rewrites both relative (`seg_00000.png`) and absolute segment URLs via `hls::rewrite_segments_to_table`, keeps the durable `embed_url` on `Session`, and re-resolves singleflight on mid-session `403` expiry with separate success (30s) and error (3s) cooldowns.
- `players::launch` passes `mpv` cache and reconnect flags (`--cache=yes`, `--cache-on-disk=yes`, `--demuxer-lavf-o=hls_playlist_type=vod,extension_picky=0,reconnect=1,reconnect_streamed=1,reconnect_on_network_error=1,reconnect_delay_max=5`).
- Defaults: port **8787**, max height **1080**, bind `0.0.0.0`.
- Runtime files: `$XDG_RUNTIME_DIR/javinfo/` (fallback `/tmp/javinfo-$UID/`).
- Sessions do not expire by default; `--ttl <hours>` optional on open.

### Stream download (`download` / `dl`)

- Resolves HLS via `missav` then `sextb`. For `surrit.com` / `c.surrit.com`, `download/resolve.rs` walks variants in `max_height` preference order (tie-breaking by `BANDWIDTH` descending), runs the 2-segment canary probe (`N/2` and `N-1`, `Range: bytes=0-65535`, `>= 6` segments), rejects `#EXT-X-MAP:` / `#EXT-X-KEY`, and tries `c.surrit.com` before `surrit.com` *per variant* so partially migrated titles (where `c.surrit.com/480p` 404s while `surrit.com/480p` is 200) still honor `--max-height` instead of jumping to a taller variant on `c.surrit.com`.
- **Segment recovery ladder (`download/http.rs`, `download/builtin.rs`):** Pass 1 downloads healthy segments fast and defers failures to the end of the run; Pass 2 retries the primary variant with backoff (`2s`, `5s`, `15s`) — except deterministic origin-missing errors (`BucketPunish`, `AccessDenied`, `404`), which fast-fail with no 22s sleep stall — then walks lazily probed & `OnceCell`-cached fallback playlists (requiring HTTP 200 `#EXTM3U` and identical segment count): same variant on sibling host first, then other variants on primary host nearest-height preferring higher (`480 -> 720 -> 1080 -> 360`), then other variants on sibling host (`--segment-fallback=any-variant|same-variant|none`). Shares `SurritHostState` adaptive switching (4 bare hard `403`s → `c.surrit.com`; any `429` → revert & lock off). Remaining dead segments are bridged up to a bounded limit (max 3 consecutive, capped total) and reported in `--json` (`retried_segments`, `substituted_segments`, `bridged_segments`, `failed_segments`). Test hook: `JAVINFO_TEST_FAIL_SEG=1998` forces primary variant failure on the given comma-separated segment indexes.
- **Cover artwork fallback (`download/http.rs`, `nfo/art.rs`):** tries `cover-n.` → `cover-t.` → `jacket_thumb_url` and validates `>= 512 B` plus image `Content-Type` (rejecting HTML/JSON error pages and tiny placeholders).
- **FFmpeg concat & bridged gaps (`download/mux.rs`):** `mux::remux` omits 188-byte `TS_NULL_PACKET` gap markers from `concat.txt` — `ffmpeg`'s concat demuxer stops demuxing on a PAT/PMT-less null packet and would silently truncate every segment after the gap.
- Saves `<CODE>.mp4` (default) or `<CODE>.mkv`, `poster.jpg`, and `<CODE>.nfo` under `<download.dir>/<CODE>/` (default `~/Downloads/<CODE>/`; respects `[download]` in `config.toml`).
- **Why `aria2c` uses an ephemeral loopback relay (`download/aria2c.rs`):** Cloudflare WAF on `surrit.com` / `c.surrit.com` rejects `aria2c`'s GnuTLS/HTTP1.1 client with `403`. Routing `aria2c` through `127.0.0.1:0` backed by our HTTP/2 `reqwest` `SegmentFetcher` keeps MissAV, Sextb PNG stripping, the segment fallback ladder, and `--proxy` working while preserving `aria2c` flags (`-j`, `-x`, `-s`, `--min-split-size`, `--max-overall-download-limit`, `--aria2c-arg`). Pass `--no-proxy=127.0.0.1,localhost` so system proxy env vars never hijack loopback fetches. Passes `--log=<part_dir>/aria2c.log` and extracts up to 5 unique `ERROR`/`errorCode` lines on failure.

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
