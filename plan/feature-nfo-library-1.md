---
goal: Scan local videos, pull javinfo metadata, write Kodi/Jellyfin NFO + artwork
version: 1.3
date_created: 2026-08-15
last_updated: 2026-08-15
owner: javinfo/cli
status: Completed
tags:
  - feature
  - nfo
  - library
---

# Introduction

![Status: Planned](https://img.shields.io/badge/status-Planned-blue)

Add one consumer command — `javinfo nfo <path>` — that walks a folder (or a single file), extracts DVD codes, calls `POST /movie` (default providers `fanza,dmm`), and writes the usual local-library sidecar set: NFO + poster + fanart + gallery + **downloaded trailer**.

**Consumer promise:** `javinfo nfo ~/Videos/JAV` is enough. Sidecars land next to the files. Nothing is moved or renamed unless the user passes `--write`.

Work is **concurrent** (tokio tasks, one shared HTTP semaphore, max **10** in-flight requests).

---

## 1. Requirements & Constraints

- **REQ-001**: `javinfo nfo <PATH>` is the only command users need. PATH is a directory or a video file.
- **REQ-002**: Recursively find video files (`.mp4`, `.mkv`, `.avi`, `.wmv`, `.m4v`, `.ts`, `.iso`, `.webm`).
- **REQ-003**: Extract a DVD/product code from the filename, then the parent folder name. Normalize (`ssis001` / `SSIS_001` → lookup as `SSIS-001`).
- **REQ-004**: Fetch metadata via existing `POST /movie`. **Default pin: `fanza,dmm`** (not the API waterfall, not missav). Same auth as `movie`.
- **REQ-005**: Write Kodi-compatible `<movie>` NFO that Jellyfin/Emby also ingest. Map **every** populated `/movie` field (not a thin title+poster subset).
- **REQ-006**: Download jacket as poster, a landscape still as fanart, remaining gallery as `extrafanart/`. **Always download the trailer** when `extra.trailerUrl` or `extra.sampleUrl` is present (prefer `trailerUrl`, else `sampleUrl`). Skip only with `--no-trailer`.
- **REQ-007**: Idempotent: skip titles that already have an NFO unless `--force`.
- **REQ-008**: `--dry-run` prints the plan and writes nothing.
- **REQ-009**: NFO always includes a comment block: `javinfo-cli` version, generation UTC time, API `source`, `dvdId`, streaming links (master + variants), and magnet URIs when the response has them. Never write the API key. Do not print stream/magnet URLs at default log level (`-v` only).
- **REQ-010**: Concurrent HTTP with a **global cap of 10** in-flight requests (lookups + images + trailer + torrent). Honor `429 Retry-After` with a shared backoff so the pack does not stampede. See §2.9.
- **REQ-011**: `--write` is **off by default**. `--write` and `--write default` are the same: move into `{DVD-ID}/` and rename the video (see §2.2). `--write torrent` = **default + torrent sidecars** (not torrent-only).
- **REQ-012**: `--provider` (comma-separated). Default `fanza,dmm`. Any other list prints a **warning that metadata may be incomplete** and continues.
- **REQ-013**: `--write torrent` **forces** `--provider javdb` (javdb is the source of magnets / torrent URLs). Print the same incomplete-metadata warning. An explicit `--provider` on the same command is ignored for the lookup (still warn once) so torrent mode cannot silently run against `fanza,dmm` and write no files.
- **SEC-001**: Config keys stay 0600. Default logs never print the API key, HLS URLs, or magnets.
- **CON-001**: CLI `MovieResult` today only keeps a thin subset. Must expand types to the documented `/movie` shape (see core `baseVideoSchema` + `movieExtraSchema` and MCP `movieResultSchema`).
- **CON-002**: Do not invent endpoints. Only `POST /movie` plus HTTP GET of media/torrent URLs already returned by the API.
- **CON-003**: Do not touch sibling repos (`core/`, `web/`, …).
- **CON-004**: Do not remux or rewrite video bitstreams to embed tags. Streams/version live in the NFO (and XML comments). Container tagging needs ffmpeg and can corrupt files — out of v1.
- **CON-005**: Use the existing tokio runtime (`rt-multi-thread`). No extra thread pool crate. Concurrency = async tasks + `tokio::sync::Semaphore(10)`.
- **GUD-001**: Consumer defaults over flags. Extra flags exist but are optional.
- **GUD-002**: In-place sidecars by default. Do not move or rename videos unless `--write`.
- **GUD-003**: Prefer `<VideoFileName>.nfo` (Kodi recommendation). Also works when many files share one folder.
- **PAT-001**: New subcommand checklist from `AGENTS.md`: `cli.rs` args + `commands/nfo.rs` + `commands/mod.rs` + `main.rs` match arm.
- **PAT-002**: Domain logic in `src/nfo/`, thin handler in `commands/`. Unit tests live next to the module (existing crate style).

### Locked product defaults (simplest consumer)

| Choice | Default | Why |
|--------|---------|-----|
| Command name | `nfo` | Matches the file people ask for |
| Layout | Sidecar next to the video | Safe; works for a flat dump and for one-folder-per-title |
| Move / rename | Off (`--write` / `--write default`) | Mutating the library is opt-in |
| `--write torrent` | default **plus** torrent sidecars | One flag, not two |
| Folder name if `--write` | `{DVD-ID}` only (ASCII) | Avoids Japanese-title path pain |
| Video name if `--write` | `{DVD-ID}{ext}` (keep `-cdN` / `-A` part suffix) | Stable, matchable |
| Torrent sidecars | Only with `--write torrent` | Magnets still listed in NFO comments either way |
| Existing NFO | Skip | Re-runs are cheap and safe |
| Trailer | Always download when URL exists | Durable local preview; `--no-trailer` opt-out |
| Gallery cap | 8 stills | Enough for extrafanart; `--max-gallery N` |
| Providers | `fanza,dmm` | Richest metadata for NFO; warn if the user changes this |
| Providers if `--write torrent` | `javdb` (forced) | Magnets / torrent URLs live on javdb; warn that metadata may be incomplete |
| Concurrency | 10 in-flight HTTP requests | Fast scan without melting the API |
| Multi-part (`-cd1`, `-A`) | Same code, one API call, one NFO per file | Cache by normalized code |
| Streams / magnets in NFO | Always, in comments | Library apps ignore them; humans/scripts can read them |
| Generator stamp | Always, XML comment + `<comment>` | `javinfo-cli {version}` + UTC time + source |

### Out of v1

Interactive match UI, watch/daemon, TV-show NFO, actor NFO libraries, embedding tags into the video container, synthesizing a fake bencoded `.torrent` when the API only has a magnet, torrent-only write without rename.

---

## 2. Consumer design

### 2.1 Happy path

```bash
javinfo nfo ~/Videos/JAV
```

```text
scan   14 videos  11 codes  3 skipped (have nfo)
ok     SSIS-001    poster fanart extrafanart×6 trailer
ok     EBOD-391    poster fanart trailer
skip   CAWD-001    already has nfo
miss   ABC-999     nothing found
skip   vacation.mp4  no DVD code
done   2 written  2 skipped  1 miss  1 no-code
```

Single file:

```bash
javinfo nfo ~/Videos/SSIS-001.mkv
```

Preview only:

```bash
javinfo nfo ~/Videos/JAV --dry-run
```

Refresh:

```bash
javinfo nfo ~/Videos/JAV --force
```

Rename + folder (`--write` == `--write default`):

```bash
javinfo nfo ~/Videos/JAV --write
javinfo nfo ~/Videos/JAV --write default
```

Rename + folder **and** torrent/magnet files (also switches provider to `javdb`):

```bash
javinfo nfo ~/Videos/JAV --write torrent
# warn: --write torrent uses provider javdb — metadata may be incomplete
```

Non-default providers (warns, then continues):

```bash
javinfo nfo ~/Videos/JAV --provider missav
# warn: --provider is not fanza,dmm — metadata may be incomplete (no gallery/cast/trailer on some providers)
```

### 2.2 On-disk layout

#### Default (in-place, no `--write`)

Kodi “long” artwork names — work in a flat folder **and** in a per-title folder. Original video name is left alone; NFO/art/trailer use that stem.

```text
~/Videos/JAV/
  [SSIS-001] foo 1080p.mp4
  [SSIS-001] foo 1080p.nfo
  [SSIS-001] foo 1080p-poster.jpg
  [SSIS-001] foo 1080p-fanart.jpg
  [SSIS-001] foo 1080p-thumb.jpg
  [SSIS-001] foo 1080p-trailer.mp4    # extra.trailerUrl or extra.sampleUrl
  extrafanart/
    fanart1.jpg
    fanart2.jpg
```

#### `--write` / `--write default` (folder + rename)

Only when the parent is the scan root, or the parent folder is **not** already the DVD id. Never nest `SSIS-001/SSIS-001/`.

Rename the video to `{dvdId}{ext}`. Keep a detected part suffix: `{dvdId}-cd1.mp4`, `{dvdId}-A.mkv`.

```text
~/Videos/JAV/SSIS-001/
  SSIS-001.mp4
  SSIS-001.nfo
  poster.jpg
  fanart.jpg
  landscape.jpg
  trailer.mp4
  extrafanart/fanart1.jpg
```

#### `--write torrent` (default **plus** torrents)

Same folder + rename as `--write default`, and also:

```text
  SSIS-001-sukebei.torrent     # real .torrent downloaded from extra.downloadLinks[].url
  SSIS-001-sukebei.magnet      # magnet URI text, when no torrent URL
```

`--write` across filesystems: `rename`, or copy+delete on `EXDEV`.

There is **no** torrent-only mode. `--write torrent` always includes default.

### 2.3 NFO field map (all data)

Source: Kodi movie NFO template (`kodi.wiki/view/NFO_files/Templates`) + full javinfo `MovieResult`.

Map every populated field. Skip only empty/null.

| NFO | API |
|-----|-----|
| XML comment (first line) | `generated by javinfo-cli {CARGO_PKG_VERSION} at {RFC3339 UTC}` |
| `<title>` | `titleEn` else `titleJa` else `dvdId` |
| `<originaltitle>` | `titleJa` |
| `<sorttitle>` | `dvdId` |
| `<outline>` | first sentence / first line of plot if long; else omit |
| `<plot>` | `commentEn` else `commentJa` else `extra.description` |
| `<runtime>` | `runtimeMins` |
| `<premiered>` / `<year>` | date part of `releaseDate` |
| `<studio>` | each `makers[]` |
| `<genre>` | each `categories[]` |
| `<set><name>` | `series` |
| `<tag>` | `label`, `site`, `serviceCode`, plus each leftover extra key we do not have a tag for |
| `<actor><name>` / `<thumb>` | `actresses[]`; thumb from `extra.actressesRich[].image` (local file if saved, else URL) |
| `<actor>` (role `actor`) | `actors[]` |
| `<director>` | `directors[]` |
| `<credits>` | `authors[]` |
| `<uniqueid type="javinfo" default="true">` | `dvdId` |
| `<uniqueid type="dmm">` | `contentId` when present |
| `<id>` | `dvdId` |
| `<ratings>` | `extra.score` + `extra.voteCount` when present (`name="javinfo"` max 10, or raw if already 0–10) |
| `<thumb aspect="poster">` | local poster path or `jacketFullUrl` |
| `<thumb aspect="banner">` / landscape | `jacketThumbUrl` or first gallery |
| `<fanart>` | local fanart + remaining `galleryFull` / `sampleImages` as extra `<thumb>` |
| `<trailer>` | local `*-trailer.mp4` / `trailer.mp4` after download; else the remote URL |
| `<country>` | `Japan` |
| `<comment>` | **generator + streams + magnets + leftover lines** (see §2.4) |

Also emit, when present:

- `<tagline>` — omit unless we have a short comment distinct from plot
- `<mpaa>` — omit (do not invent a rating)
- `<url>` or a line in `<comment>` — `extra.pageUrl`

Escape XML (`& < > " '`). No empty wrapper tags.

### 2.4 Comment block (streams, magnets, version)

Always written. This is where streaming links and magnets live so Kodi/Jellyfin still parse the structured tags.

XML comment at the top of the file:

```xml
<!-- generated by javinfo-cli 0.1.3 at 2026-08-15T12:00:00Z source=fanza -->
```

`<comment>` body (plain text, one fact per line):

```text
javinfo-cli 0.1.3
generated 2026-08-15T12:00:00Z
source fanza
dvdId SSIS-001
contentId ssis001
pageUrl https://…
stream.master https://…/playlist.m3u8
stream.variant https://…/1280x720/video.m3u8
stream.variant https://…/842x480/video.m3u8
magnet name=sukebei hash=… magnet:?xt=urn:btih:…
torrent.url https://…/file.torrent
trailerUrl https://cdn.javinfo.dev/…
sampleUrl https://cdn.javinfo.dev/…
```

Any other leftover extra field that has no dedicated tag is appended as `extra.{key} {value}`.

Do **not** put the API key here. Do **not** remux these into the video file in v1.

### 2.5 Code extraction

Apply to **filename stem first**, then **parent directory**.

1. Strip common junk: resolution (`1080p`, `4k`), source (`bluray`, `webrip`), tags (`uncensored`, `leak`, `subtitle`, `c|ch|zh`). **Remember** part suffixes (`-cd1`, `-cd2`, `-pt1`, `_A`, `-A`) so `--write` can put them back on the new name.
2. Match, case-insensitive:
   - Standard: `\b([A-Z]{2,7})[-_ ]?(\d{2,5})\b` → `{PREFIX}-{NUM}` (keep numeric padding as found).
   - FC2: `\bFC2[-_ ]?(?:PPV[-_ ]?)?(\d{5,8})\b` → `FC2-PPV-{num}`.
   - Numeric-prefix makers: `\b(\d{3}[A-Z]{2,6})[-_ ]?(\d{2,5})\b` (e.g. `300MIUM-001`).
3. Lookup uses the normalized code. After a hit, prefer API `dvdId` for NFO `sorttitle` / folder / `--write` filename.
4. No match → `no-code`, do not call the API.

Cache `normalized_code → MovieResponse` (shared, mutex/`OnceCell` map) for the run so multi-part files and concurrent tasks cost one `/movie`.

### 2.6 Flags

```text
javinfo nfo <PATH>
  --dry-run
  --force
  --write [default|torrent]   # bare `--write` = default
  --provider <LIST>           # default fanza,dmm
  --no-images
  --no-trailer
  --max-gallery <N>           # default 8
  --json                      # machine-readable summary
```

`--write` clap:

- `num_args = 0..=1`, `default_missing_value = "default"`.
- Allowed values: `default`, `torrent`.
- `--write` / `--write default` → folder + rename.
- `--write torrent` → folder + rename **and** torrent/magnet sidecars.
- Unknown value → clap error.
- Not repeatable. No `--write --write torrent`.

`--provider` clap:

- Long `--provider`, value name `LIST`, default `"fanza,dmm"`.
- Same comma-separated meaning as `movie --providers`.
- Effective providers:
  1. If write mode is `torrent` → always `javdb`. Print:

     `warn: --write torrent uses provider javdb — metadata may be incomplete`

     If the user also passed `--provider …`, append that their flag was ignored.
  2. Else if the normalized list is not exactly `{fanza, dmm}` (order-insensitive) → use the user’s list and print:

     `warn: --provider is not fanza,dmm — metadata may be incomplete`
  3. Else → `fanza,dmm`, no warning.
- Send the **effective** list on `POST /movie` as `providers`.

No `--organize`. No `--providers` alias on this command (keep `nfo` to `--provider`). No config file section in v1.

### 2.7 Trailer download

Always attempted when a URL exists and `--no-trailer` is not set.

1. Prefer `extra.trailerUrl`, else `extra.sampleUrl`.
2. GET through the same 10-slot HTTP semaphore (javinfo-cli UA, no missav Referer). Media client timeout longer than `/movie` (e.g. 120s) — previews are small but not JSON.
3. Write `{stem}-trailer.mp4` (in-place) or `trailer.mp4` (inside `--write` folder). Atomic `.part` then rename.
4. Sniff content-type / magic if the URL has no `.mp4`; still use `.mp4` as the library name (DMM/CDN samples are mp4).
5. Failure is a warning; NFO + poster still count as `ok`. `<trailer>` then falls back to the remote URL.
6. Skip if the local trailer file already exists unless `--force`.

### 2.8 `--write torrent`

Only when the write mode is `torrent` (which **includes** default).

Sources, in order, from `MovieExtra`:

1. `downloadLinks[]` (javdb): if `url` looks like an HTTP(S) `.torrent` (or `content-type` is bittorrent), download bytes → `{stem}-{safeName}.torrent`.
2. Else if `magnet` is set → `{stem}-{safeName}.magnet` containing the magnet URI plus a trailing newline. **Do not** invent a bencoded `.torrent` from a magnet (no piece list).
3. `torrents[]` (magneto): same rule — download if there is a real torrent URL; otherwise `{stem}-{safeName}.magnet` from `magnetUri`.

`safeName` = `downloadLinks[].name` or hash prefix or `1`, `2`, … sanitized to `[A-Za-z0-9._-]`.

Skip if the sidecar already exists unless `--force`.

Magnets are **also** always listed in the NFO comment block, even without `--write torrent`.

`--write torrent` does not require a manual `--provider javdb`. The command switches it for you and warns once.

### 2.9 Concurrency

Constant: `NFO_MAX_IN_FLIGHT: usize = 10`.

Model: tokio tasks, **not** OS thread-per-file.

```text
scan (sync walk) → unique codes
                 ↘
  for each video: spawn task
       │
       ├─ shared movie cache (one POST /movie per code)
       ├─ acquire semaphore permit
       │     POST /movie  OR  GET image/trailer/torrent
       ├─ release permit
       └─ write files for that video
```

Rules:

1. **One global `Semaphore(10)`** covers every outbound HTTP call: `/movie`, poster, fanart, gallery, actress thumbs, trailer, torrent file.
2. Titles run concurrently (`JoinSet` / `buffer_unordered`). Disk writes for different titles may overlap; do not hold the HTTP permit while writing XML or renaming files.
3. **Movie cache:** `Mutex<HashMap<String, Arc<OnceCell<Result<MovieResponse, …>>>>>` (or equivalent) so two tasks with `SSIS-001-cd1` and `SSIS-001-cd2` share one lookup.
4. **429:** parse `Retry-After`. Sleep that long **before retrying that request** (max 3 tries). While backing off, other tasks that acquire a permit may still run; if 429s keep coming, they will back off too. Do not raise the cap above 10.
5. **401 / 402:** set a shared cancel flag; remaining tasks abort new `/movie` calls. In-flight GETs may finish.
6. **Timeouts:** `/movie` stays at the existing 30s client timeout. Media GETs use a separate reqwest client (120s) so a fat trailer does not share the JSON timeout — both clients still take a permit from the same semaphore.
7. Progress lines may interleave; prefix with the code (`ok     SSIS-001    …`). `--json` emits one object at the end (collect results).
8. `--dry-run` does not take HTTP permits except `/movie` (still needed to show what would be written). Images/trailer/torrent are listed, not fetched.

Account limit is 60 `/movie` per minute. Ten concurrent lookups can burst then 429 — that is expected; Retry-After handles it. Do not add a second homemade rate limiter unless 429s prove noisy.

### 2.10 Errors

Per-file failures do not abort the scan. Auth (`401`) / balance (`402`) abort remaining lookups. `429` sleeps `Retry-After` and retries that request up to 3 times. `404` is `miss`. Exit `0` if at least one file succeeded or was a clean skip; exit `1` if nothing was written **and** there was at least one hard error (auth, I/O). `miss` / `no-code` alone is exit `0` with a summary.

A failed trailer or torrent download is a warning; NFO + art still count as `ok`.

---

## 3. Implementation Steps

### Implementation Phase 0 — API types

- GOAL-001: Deserialize the full `/movie` result the CLI already receives but currently drops.

| Task | Description | Completed | Date |
|------|-------------|-----------|------|
| TASK-001 | Expand `MovieResult` / `MovieExtra` in `src/api/types.rs` to match MCP `movieResultSchema` / core `baseVideoSchema` + `movieExtraSchema` (including `downloadLinks`, `torrents`, `streams`, `sampleUrl`, `trailerUrl`, `galleryFull`, `actressesRich`). Keep `#[serde(default)]` + camelCase. Arrays default `[]`. | | |
| TASK-002 | Add fixtures: r18-rich (actresses, makers, gallery, sampleUrl/trailerUrl) **and** keep a missav-thin fixture so streams still parse. Add a javdb-shaped fixture with `downloadLinks.magnet` + torrent `url`. | | |

### Implementation Phase 1 — Pure library logic

- GOAL-002: Code parse, path layout, NFO XML — no network.

| Task | Description | Completed | Date |
|------|-------------|-----------|------|
| TASK-003 | `src/nfo/code.rs` — extract + normalize + remember part suffixes. Table-driven tests. | | |
| TASK-004 | `src/nfo/scan.rs` — walk PATH, filter video extensions, skip hidden dirs (`.`, `@eaDir`, `#recycle`). | | |
| TASK-005 | `src/nfo/write.rs` — escape + emit full `<movie>` XML including comment block (version, source, streams, magnets). Snapshot tests: rich r18, thin missav+streams, javdb+magnets. | | |
| TASK-006 | `src/nfo/layout.rs` — given video path + code + write mode (`off` / `default` / `torrent`), compute target dir, renamed stem, artwork names, trailer name, torrent sidecar names. Tests: flat; `--write` / `--write default`; `--write torrent` includes rename; already foldered (no nest); part suffix preserved. | | |
| TASK-007 | `src/nfo/provider.rs` — default `fanza,dmm`; `effective_providers(write_mode, user_list)` → (`javdb` if torrent else user/default); warning copy. Tests: default, order-insensitive, torrent forces javdb even if user passed `fanza,dmm`. | | |

### Implementation Phase 2 — Concurrent media + command

- GOAL-003: Download art/trailer/torrents under a 10-slot semaphore, wire the CLI.

| Task | Description | Completed | Date |
|------|-------------|-----------|------|
| TASK-008 | `src/nfo/http.rs` — shared `Semaphore(10)` + movie client + media client (120s). Helper `with_permit` + 429 retry (3). | | |
| TASK-009 | `src/nfo/art.rs` — GET URL → file. Atomic `.part` then rename. Includes trailer (`trailerUrl` then `sampleUrl`). Skip existing unless `--force`. | | |
| TASK-010 | `src/nfo/torrent.rs` — `--write torrent`: download real `.torrent` or write `.magnet`. Unit tests on URL vs magnet branching (no live DHT). | | |
| TASK-011 | `src/nfo/run.rs` — scan → spawn tasks → shared movie cache → optional `--write` move/rename → NFO → art/trailer → optional torrents. Join all; print per-code lines. | | |
| TASK-012 | `src/cli.rs` `NfoArgs`: `--write [default\|torrent]`, `--provider` default `fanza,dmm`. `commands/nfo.rs`, `commands/mod.rs`, `main.rs` dispatch. Warn on non-default provider and on `--write torrent` → javdb. | | |
| TASK-013 | README + `AGENTS.md` command table. | | |

### Implementation Phase 3 — Verification

- GOAL-004: Prove it without a live library.

| Task | Description | Completed | Date |
|------|-------------|-----------|------|
| TASK-014 | `cargo test` for code/layout/xml/provider/torrent-branch. Optional `#[ignore]` integration that needs `JAVINFO_API_KEY`. | | |
| TASK-015 | `cargo clippy --all-targets -- -D warnings` + `cargo build`. | | |

---

## 4. Alternatives

- **ALT-001**: `--write` on by default (folder + rename). Rejected: mutating the library is the one action that can wreck a dump. Opt-in only.
- **ALT-002**: Flag name `--organize`. Rejected: user asked for `--write` / `--write torrent`.
- **ALT-003**: `--write torrent` = torrent sidecars only. Rejected: user said torrent **includes** default.
- **ALT-004**: Repeatable `--write --write torrent`. Rejected: `--write torrent` is sufficient once torrent implies default.
- **ALT-005**: Always organize into `{CODE} {title}/`. Rejected: title sanitization. `{CODE}` only.
- **ALT-006**: `javinfo library scan` nested subcommands. Rejected: extra words for the same action.
- **ALT-007**: Write only `movie.nfo` (short names). Rejected as the sole format: Kodi ignores `movie.nfo` unless “movies in separate folders” is on. Long names by default; short names inside `--write` folders.
- **ALT-008**: New API endpoint for “library pack”. Rejected: do not invent endpoints; `/movie` already has the fields.
- **ALT-009**: Default provider waterfall or pin `missav` like `serve`. Rejected: NFO wants r18/fanza/dmm metadata + gallery + trailer. Default is `fanza,dmm`; other pins warn.
- **ALT-010**: Embed title/comment/streams into the mp4/mkv atoms. Rejected for v1: needs remux/tag crates or ffmpeg; can corrupt files. NFO comments are the durable place.
- **ALT-011**: Build a fake `.torrent` from a magnet (bencode with only `magnet-uri`). Rejected: most clients reject it. Write `.magnet` text + put the URI in the NFO comment. Download a real `.torrent` when the API has an HTTP url.
- **ALT-012**: Sequential `/movie`. Rejected: user asked for a concurrent scan, cap 10.

---

## 5. Dependencies

- **DEP-001**: Existing `reqwest` + `tokio` (`rt-multi-thread`, `sync`) + `regex` + `serde`. No new crates in v1 (XML is a small writer + escape). `tokio::sync::Semaphore` is already available via the `sync` feature.
- **DEP-002**: `POST /movie` at `https://api.javinfo.dev` (or config `base_url`) with `providers: "fanza,dmm"` unless `--provider` overrides or `--write torrent` forces `javdb`.
- **DEP-003**: Media URLs from the response (`jacketFullUrl`, `extra.galleryFull` / `sampleImages`, `extra.trailerUrl` / `extra.sampleUrl`). `sampleUrl` is already CDN-rewritten by the API (`cdn.javinfo.dev`) so JP geo-block is not the CLI’s problem. Trailer is downloaded, not only linked.
- **DEP-004**: Account rate limit 60 rpm; `/movie` billed on HTTP 200 only. Ten concurrent lookups may 429; Retry-After is the throttle.
- **DEP-005**: Torrent bytes only from HTTP(S) URLs already on `downloadLinks` / `torrents`. No DHT, no tracker scrape.

---

## 6. Files

- **FILE-001**: `src/api/types.rs` — expand movie types + fixtures
- **FILE-002**: `src/nfo/mod.rs` — module root (`NFO_MAX_IN_FLIGHT = 10`)
- **FILE-003**: `src/nfo/code.rs` — DVD-id parse
- **FILE-004**: `src/nfo/scan.rs` — filesystem walk
- **FILE-005**: `src/nfo/layout.rs` — output paths + `--write` rename
- **FILE-006**: `src/nfo/write.rs` — NFO XML + comment block
- **FILE-007**: `src/nfo/provider.rs` — default providers + warning
- **FILE-008**: `src/nfo/http.rs` — semaphore + 429 retry + two clients
- **FILE-009**: `src/nfo/art.rs` — image + trailer download
- **FILE-010**: `src/nfo/torrent.rs` — `.torrent` / `.magnet` sidecars
- **FILE-011**: `src/nfo/run.rs` — concurrent pipeline
- **FILE-012**: `src/commands/nfo.rs` — CLI handler
- **FILE-013**: `src/commands/mod.rs`, `src/cli.rs`, `src/main.rs` — wire-up
- **FILE-014**: `README.md`, `AGENTS.md` — user + agent docs
- **FILE-015**: `plan/feature-nfo-library-1.md` — this plan

---

## 7. Testing

- **TEST-001**: Code parser: `SSIS-001.mp4`, `ssis001.mkv`, `[SSIS-001] foo.mp4`, `SSIS-001-uncensored-1080p-cd1.mkv` (part `cd1`), `FC2-PPV-1234567.mp4`, `300MIUM-001.mp4`, `vacation.mp4` (none).
- **TEST-002**: NFO writer: full r18-like result → escaped XML with expected tags; thin missav result → title + uniqueid + poster + `stream.master` in `<comment>`; javdb magnets appear in `<comment>`; XML header contains `javinfo-cli` and `CARGO_PKG_VERSION`.
- **TEST-003**: Layout: flat dump; `--write` and `--write default` equivalent (folder + `SSIS-001.mp4`); `--write torrent` same layout **plus** torrent sidecar paths; already foldered (no nest); part suffix → `SSIS-001-cd1.mp4`.
- **TEST-004**: Skip when `<stem>.nfo` exists; `--force` overwrites.
- **TEST-005**: Existing types test still parses missav streams; new fixture parses `downloadLinks` and `trailerUrl`.
- **TEST-006**: Torrent branch: HTTP `.torrent` url → `.torrent` path; magnet-only → `.magnet` path; never emit a fake bencode file.
- **TEST-007**: Provider helper: default `fanza,dmm`; `dmm,fanza` counts as default (no warn); `missav` and `fanza,dmm,javdb` warn; `--write torrent` → effective `javdb` + warn even when `--provider fanza,dmm`.
- **TEST-008**: Trailer picker: `trailerUrl` wins over `sampleUrl`; missing both → no trailer GET.

---

## 8. Risks & Assumptions

- **RISK-001**: `fanza,dmm` may 404 titles that only exist on javdb/missav. User can `--provider …` and gets a completeness warning. Do not auto-retry other providers (that would double-bill).
- **RISK-002**: `--write` across filesystems. Use copy+delete when `rename` fails with `EXDEV`.
- **RISK-003**: False-positive codes in random filenames. Conservative regex + skip `no-code` is better than calling `/movie` on junk (that costs money).
- **RISK-004**: Trailer + gallery volume. Cap gallery at 8; trailer is a short preview. One failed image/trailer is a warning, not a failed title if NFO + poster wrote.
- **RISK-005**: HLS URLs in NFO expire. They are comments, not playback contracts. Local `*-trailer.mp4` is the durable preview.
- **RISK-006**: `--write` can overwrite `SSIS-001.mp4` if that name already exists. If the target path exists and is a different file, skip rename and warn (never clobber another video).
- **RISK-007**: 10 concurrent `/movie` can 429 against the 60 rpm account cap. Retry-After is the intended brake.
- **RISK-008**: `--write torrent` uses javdb, so NFO may lack gallery/cast/trailer that fanza/dmm would have had. Warning is mandatory; do not silently dual-fetch (that would double-bill).
- **ASSUMPTION-001**: Users already have video files on disk. This command does not download movies.
- **ASSUMPTION-002**: “Usual library format” = Kodi movie NFO + local artwork names that Jellyfin/Emby also read.
- **ASSUMPTION-003**: Trailer file = download of `extra.trailerUrl` or `extra.sampleUrl`. HLS stays in NFO comments (and `javinfo serve` / `open`).
- **ASSUMPTION-004**: “Magnet as torrent files” means: real `.torrent` when the API has a file URL; otherwise a `.magnet` sidecar plus the URI in NFO comments.
- **ASSUMPTION-005**: “Multi-threaded” means the existing multi-thread tokio runtime + async tasks, not `std::thread` per file.

---

## 9. Related Specifications / Further Reading

- Kodi movie NFO: https://kodi.wiki/view/NFO_files/Movies
- Kodi NFO templates: https://kodi.wiki/view/NFO_files/Templates
- Kodi local artwork names: https://kodi.wiki/view/Movie_artwork
- javinfo `/movie` docs: https://docs.javinfo.dev/docs/api/movie
- Rate limits: https://docs.javinfo.dev/docs/rate-limits
- Canonical result shape: `../core/packages/providers/src/base.ts` (`baseVideoSchema`, `movieExtraSchema`)
- Permissive consumer schema: `../mcp/src/index.ts` (`movieResultSchema`)
- CLI conventions: `AGENTS.md`
