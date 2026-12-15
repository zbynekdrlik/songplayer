---
paths:
  - "crates/sp-server/src/peer/**"
  - "crates/sp-core/src/config.rs"
  - "crates/sp-server/src/db/models_peer*.rs"
  - "crates/sp-server/src/db/mod_tests_v29.rs"
  - "crates/sp-server/src/db/mod_tests_v30.rs"
  - "crates/sp-server/src/db/mod_tests_v31.rs"
  - "crates/sp-server/src/lyrics/queue_sql.rs"
  - "crates/sp-server/src/downloader/mod.rs"
  - "crates/sp-server/src/downloader/mod_tests_peer.rs"
  - "crates/sp-server/src/stems/worker.rs"
  - "crates/sp-server/src/lyrics/worker.rs"
  - "crates/sp-server/src/reprocess/mod.rs"
  - "crates/sp-server/src/stems/worker_tests_peer.rs"
  - "crates/sp-server/src/lyrics/worker_tests_peer.rs"
  - "crates/sp-server/src/reprocess/tests_peer.rs"
  - "e2e/post-deploy-peer-serving.spec.ts"
  - ".github/workflows/deploy-pp.yml"
  - "scripts/pp_deploy_pick.py"
  - "scripts/setup-runner.ps1"
  - "scripts/tests/test_deploy_pp_workflow.py"
  - "scripts/tests/test_pp_deploy_pick.py"
  - "e2e/post-deploy-pp*.ts"
  - "e2e/peer-probe-gate*.ts"
  - "e2e/pp-scenes*.ts"
---

# The node exchange (#229): serve what you have, ask peers first

Every SongPlayer node (SNV, PP) is to serve what it has processed and ask its
peers before a heavy job, so no node redoes what another already did.

Spec: `docs/superpowers/specs/2026-10-06-pp-site-node-exchange-design.md`.

Lane 1 ships the settings, their validation and the status route below.
Lane 2 ships the exchange's vocabulary: kinds, versions, wire types, the job
board. Lanes 3–5, one combined lane (ROZHODNUTÉ 6031694082), ship this
node's catalog with its sha256 cache, the peer API with SNV's serving gate,
and the peer client with the probe. Lane 6 ships the PP deploy
(`deploy-pp.yml`, its runner label and PP's post-deploy subset, below).
Lanes 7–9, one combined lane (design record 6035823568), ship the ask-first
core and its four hooks: the download, stem, lyrics and metadata-repair
workers ask their peers before they run a job (below, from "Ask first").
The PP lyrics lane (PP audit 6054582866, design record 6056986290) makes
PP wait for SNV's lyrics and replace a track it made itself ("The lyrics
wait for a peer that has the song", below).

## Settings (`peer::config::NodeConfig`, read live — no restart)

- `node_name` (`snv`, `pp`): 1–32 of `a-z`, `0-9`, `-`, trimmed. Empty = the
  exchange is OFF.
- `peer_api_key`: at least 32 characters, trimmed. The key THIS node's peer
  API will accept; empty = not serving.
- `peers`: a JSON list `[{name, base_url, key, cf_client_id?,
  cf_client_secret?}]`, the peers asked first. Each peer:
  - `name`: a node name (as above), not this node's own name, no peer twice;
  - `base_url`: `http(s)://host[/path]`, no query, no fragment, no
    whitespace, no `user:password@` before the host (it would show in clear:
    only the key and the Cloudflare secret are masked);
  - `key`: the peer's `peer_api_key`, at least 32 characters;
  - `cf_client_id` + `cf_client_secret`: a Cloudflare Access service token,
    both or neither.
- `peer_transfers_paused` = `"true"` (exactly, trimmed): no new transfer
  either way (`sp_core::config::peer_transfers_paused`, read through
  `Exchange::transfers_paused`, which WARNs a failed read and reads it as not
  paused): the peer API answers 503 on every route, `Exchange::fetch`
  refuses, the hasher stops. A transfer already running finishes.
- `peer_serve_max_mbps` (1..=10000, default 20): what this node sends, parsed
  by `sp_core::config::peer_serve_max_mbps`: the peer API's upload cap.
- `NodeConfig::load` reads the three exchange settings from the database on
  each use, so a saved change applies at once. A config that does not hold
  is an `Err` with the reason; the reason names settings, peers and
  positions, never a secret. `NodeConfig`'s and `PeerConfig`'s `Debug` show
  the mask.
- Secrets: the settings API masks `peer_api_key` and each peer's `key` /
  `cf_client_secret`, keeps them on a masked PATCH, and refuses (400,
  nothing written) a PATCH whose exchange setting does not hold — see
  `settings-masking.md`.
- A masked peer secret stays where it was stored for
  (`peer::config::unmask_peers`): a masked `key` only with the stored
  `base_url`, a masked `cf_client_secret` only with the stored `base_url`
  and `cf_client_id`; a peer re-pointed at another host sends its secrets
  again in clear, else 400. The settings PATCH has no login, so this is
  what stops a LAN page from routing the stored key and Cloudflare token to
  its own host: the peer client (`peer::client`) sends them to `base_url`.
- Set them only through the secret channel: `airuleset.py secret exec <NAME>
  -- python3 <script>`, where the script PATCHes `/api/v1/settings` from the
  env var (the `lyrics-eval-backends.md` recipe). Never in chat, on a command
  line or in a commit.

## `GET /api/v1/exchange/status` (`peer::lan`, LAN API, no peer key)

- Answers `{node_name, serving, transfers_paused (the operator's own
  pause), background_hold (#230), config_error, peers:
  [{name, base_url, has_key, cf_access, last_read}], catalog: {files,
  listed, queued}, jobs}` — never a key or a Cloudflare secret. `serving` =
  a node name and a key (the peer API answers); `cf_access` = a Cloudflare
  Access token is configured for that peer; `last_read` = that peer's last
  catalog read since this process started (`client::LastRead`: ok, at,
  artifacts, jobs, latency_ms, error), `null` before one; `catalog` =
  `catalog::counts` (the files the rows name, how many are hashed so
  listed, the queued job entries listed), `null` when the rows cannot be
  read (WARNed); `jobs` = the board's running jobs; `follow` = the
  lyrics this node followed from its peers (#264, "The lyrics follow
  the peer's copy" below); `title_follow` = the titles, the same shape
  (#269, "The titles follow the peer's" below).
- A config that does not hold reads as the exchange OFF (no node, not
  serving, no peer) plus `config_error` = the reason.
- `POST /api/v1/exchange/probe` (LAN, no key) reads every peer's catalog
  now, one after the other: `[{name, base_url, ok, artifacts, jobs,
  latency_ms, error}]`, 409 with the reason when the settings do not hold.
  It is the live gate of PP → SNV through Cloudflare (PP's post-deploy
  subset calls it, "PP deploy" below).
- `POST /api/v1/exchange/probe/transfer` (LAN, no key; `peer::transfer_probe`,
  the #229 follow-up lane) transfers one real artifact of every peer now:
  `[{name, base_url, ok, artifact, bytes, sha256, latency_ms, error}]`.
  - Per peer: its catalog read now, its smallest non-empty FILE artifact
    (`transfer_probe::pick`; a `metadata` entry is answered from a row, not
    through the file path), at most `PROBE_MAX_BYTES` (64 MiB).
  - Fetched through `PeerClient::fetch_unslotted` (the same request, size
    bound and sha check as an adoption) into a temp dir under the OS temp
    dir, NEVER the cache, removed when the probe ends. `bytes` / `sha256`
    are what arrived, read back. A fresh temp dir holds no part, so no
    `Range` request is sent: Range through Cloudflare stays unproven by the
    gate (the adoptions' resume uses it).
  - Bounded in time too: `PROBE_MAX_TIME` (300 s per peer, the catalog
    read included, under the gate's 330 s request bound with PP's one
    peer; phase 2, with more peers probed one after another, can pass
    that bound). A transfer that trickles past it fails (`the probe took
    over 300s`), its temp dir removed, and the probe lock is free for the
    next gate run. Known limit: on Windows a blocking write still holding
    the part when the bound fires can make that removal fail silently,
    leaving at most 64 MiB in `%TEMP%\songplayer-peer-probe-*`.
  - It does NOT take the per-peer transfer slot: its part is its own and
    small, and the gate must not wait behind the workers' queued transfers
    (a `tokio::sync::Mutex` serves them in arrival order, up to one per
    worker, a whole video among them). `fetch` takes the slot and calls
    `fetch_unslotted`; only the probe calls the latter directly.
  - Refused (per peer, `ok: false`) while this node's transfers are paused,
    with no catalog read either. One probe at a time: a second answers 409
    (`Exchange::transfer_probe`, a lock per node); settings that do not hold
    answer 409 too.
  - PP's post-deploy subset calls it (`transferFailures`, "PP deploy"
    below).
- Later lanes may ADD fields to `ExchangeStatus` / `PeerStatus`.

## Wiring

- `peer::Exchange { pool, cache_dir, board, client, transfer_probe,
  follow, title_follow, fx }` (`client`, `transfer_probe`, `follow` and
  `title_follow`, the lyrics' and the titles' follow memory, are
  `pub(crate)`; #355: `fx` = the playlist-sound register a push updates,
  `playlist_fx::global()` in production, a test node's own through
  `Exchange::with_fx`, which `rig::TestNode` uses; `cache_dir` holds the `{yt}_lyrics.json` the catalog names
  and the fetch parts dir `<cache>/peer/`; `board` = the jobs announced as
  running, below), built once by `lib.rs` right after `AppState`:
  `Exchange::new(pool, cache_dir) -> Arc<Exchange>` (it builds the board and
  the peer client). `lib.rs` spawns `peer::hasher::run` next to it and hands
  a clone to each asking worker (`with_peer`, "Ask first" below).
- `peer::router(exchange)` = `lan::router` (status, probe, transfer
  probe) merged with
  `api::router` (the peer API); `lib.rs` merges it into the app's router at
  "11. Axum HTTP server". `merge` is valid because only `api::router` (the
  dashboard's) carries a fallback (the SPA): axum panics when merging two
  routers that both have one, so an exchange router never gets a fallback.
  The peer routes get none of the dashboard's layers (no CORS).
- `Exchange::transfer_probe` (a `tokio::sync::Mutex<()>`) is held while a
  transfer probe runs: one at a time per node (`lan::probe_transfer`).
- Tests: `peer/lan_tests.rs` (the route through `peer::router` + `oneshot`
  over a migrated in-memory database; the merge exactly as `lib.rs` does it,
  `api::router` with a dist dir merged with `peer::router`, still serving
  the SPA), `peer/config_tests.rs`, `api/settings_tests.rs`. On the box:
  `e2e/post-deploy-settings-masked.spec.ts` reads the status read-only.

## Kinds, versions, jobs (`peer::kind`, `peer::wire`, `peer::board`)

- Kinds (`kind::ArtifactKind`, serde snake_case): `video`, `audio`,
  `stem_vocals`, `stem_instrumental`, `lyrics`, `metadata`; `parse` reads a
  URL segment (exact, never `unknown`). An unknown kind (a newer peer's
  `dub`) reads as `Unknown`.
- `Catalog::sanitized` keeps only what this node can use (Review Focus 3):
  - an entry needs a known kind and a valid YouTube id; an artifact also a
    sha256 as 64 lowercase hex digits; a job also a known state and a
    `node` that is a node name (`peer::config::valid_name`);
  - separately, the catalog's own `node` reads as `""` when it is not a
    node name;
  - a time (`updated_at`, `started_at`) is rewritten in the canonical form
    (`wire::checked_time` = `ms_to_rfc3339` of the parsed instant: UTC,
    milliseconds, `Z`), never kept as the peer's text; one that is not an
    RFC 3339 time, or whose canonical form would not read back (a year
    outside 0000..=9999 once in UTC), reads as `None` (the entry stays);
  - a queued entry's `started_at` is dropped.

  A peer is named by its CONFIGURED name (`PeerConfig::name`), never by the
  `node` it sends. Times are information only, never a decision's input.
- A node takes a peer's artifact only at ITS OWN current format
  (`kind::acceptable`): `MEDIA_VERSION` (video/audio), `STEMS_VERSION`,
  `LYRICS_PIPELINE_VERSION` (equality — a dev peer's newer lyrics are not
  taken). Bump `MEDIA_VERSION` / `STEMS_VERSION` in the same change that
  alters that output.
- The metadata version says who named the title (`kind::metadata_version`):
  `manual` = 2 (an operator); the chain's provider label `gemini` (the
  Claude provider writes it too) with `gemini_failed = 0` = 1; everything
  else = 0 (a parser): `regex` — also the one written with `gemini_failed =
  0` when no provider is configured (`metadata::fallback_from_title`) — no
  source, a label this node does not know, a row in the repair queue. A
  version ≥ 1 is taken. The plan's code ranked every labelled non-manual
  row with `gemini_failed = 0` as a provider's, which would have advertised
  a no-provider regex guess as a provider title (#229 comment 6030334867).
  A new `sp_core::metadata::MetadataSource` variant must be ranked here:
  the exhaustive `rank` match in
  `kind_tests.rs::every_metadata_source_label_is_ranked` stops compiling
  until it has an arm there; add it to that test's list and to
  `metadata_version` too (the list is not checked for completeness).
- Jobs (`kind::Job`): Download (needs video+audio, makes
  video+audio+metadata), Lyrics, Stems (needs and makes both stems).
- A catalog's job entry is `wire::CatalogJob { youtube_id, kind, node,
  state, started_at }`, one per kind the job makes. `state` = `running` |
  `queued`: the catalog lists a node's QUEUED jobs too (the plan's
  decisions), and a node waits for either (`peer::decide`).
  `started_at` is set only for a running job (`null` for a queued one).
  `Catalog::announces(id, kinds)` = a running OR queued job (lane 7's
  Wait). The plan's lane-2 text calls these `RunningJob` / `Catalog::runs`:
  the code names them `CatalogJob` / `announces` (the plan's later lanes
  already use the new names).
- A RUNNING job is announced by the in-memory `board::JobBoard` while its
  `#[must_use]` `JobGuard` lives (`Exchange::announce(youtube_id, job)`); a
  crash takes the announcements along, never a DB row. `Exchange::ask`
  answers a job it runs here with `Local(JobGuard)`; the download, stem and
  lyrics hooks hold it until the job ends ("Ask first" below). A second
  guard of the same job keeps the first one's start; the last guard to drop
  ends it.
  `JobBoard::snapshot(node)` = the running entries, sorted by YouTube id,
  then by the kind's WIRE NAME (`stem_instrumental` before `stem_vocals`,
  not the enum's order).
- QUEUED entries are not on the board: the catalog adds them from the rows
  (`peer::queued`, below). A download in progress is still a queued row
  (`normalized = 0`) AND on the board, so `catalog::listed_jobs` lists each
  `(id, kind)` once: as running when the board holds it.
- The tie-break for queued jobs (design record 6035823568): a node waits
  only for a peer listed in its OWN `peers` (`Exchange::ask` reads only
  those catalogs). SNV lists none in phase 1, so SNV asks nobody and every
  job there runs at once; PP waits for SNV's queued and running jobs.
  OPEN for phase 2 (SNV listing PP): two nodes with the same song queued
  would each wait on the other's queued entry for the full 2 h, then both
  process it. A rule keyed on the names needs each node's configured name
  for a peer to equal that peer's own `node_name` (nothing checks that yet;
  `PeerRead.peer` vs the sanitized `Catalog.node` is where to compare).
- `wire::PeerMetadata::to_bytes` = the metadata artifact's canonical bytes
  (serde field order; the catalog's metadata sha256 is over them, and the
  artifact route serves them). Times: `now_ms`, `ms_to_rfc3339` (`2026-10-06T16:00:00.123Z`; an
  instant out of chrono's range = `""`), `rfc3339_to_ms` (any offset,
  trimmed).
- Tests: `peer/kind_tests.rs`, `peer/wire_tests.rs` (a newer peer's
  catalog: Review Focus 3), `peer/board_tests.rs`. A sha256 in a test is
  built (`"0123456789abcdef".repeat(4)`): the staging hook refuses a 40+
  character hex literal.

## The catalog and its sha256 cache (`peer::catalog`, `peer::hasher`, V29)

- The catalog comes from this node's OWN rows (`catalog::artifact_files`):
  - per YouTube id the lowest row with an audio (rows share files, #136):
    its video, its audio, and its stems only when a row of the video with
    that audio has `stem_status = 'done'`, named after the CURRENT audio
    (`stems::stem_paths`);
  - `{yt}_lyrics.json` at the highest pipeline version of the video's rows
    with lyrics, never when ANY row of the video (lyrics or not) is
    dub-requested or carries `gemini-live-translate`: that one file per
    video is then the dub's subtitles (Review Focus 5);
  - metadata from the lowest row with a song (`metadata_for`);
  - a YouTube id that is not one is never listed.
- A file is listed only once `peer_hashes` (V29, `db::models_peer`) holds it,
  keyed by path, valid while size + mtime match. Building a catalog reads no
  file. `updated_at` = when it was hashed; `?since=` keeps files hashed
  strictly after it; metadata entries have no time and are always listed;
  jobs are always listed. A file rewritten under the same path keeps its
  old sha and size in the catalog until the hasher's next pass reaches it:
  a fetch then fails closed (size bound, sha check) and asks again later.
- While the hasher runs (`hasher::should_hash`: serving, not paused), a
  file the rows name that is on disk but not hashed yet is announced as its
  job, QUEUED (`catalog::unhashed`, `Job::making`; #229 finding
  6036287850): a job that just ended here is otherwise neither announced nor
  listed until the next hash pass (up to ~70 s), and a peer waiting for it
  would read "nobody has it" and redo it. A file missing from disk is no
  job. Only the unhashed paths are stat'ed: in steady state, only a file
  the rows name that is missing from disk. A node that does not serve (PP
  in phase 1) announces none: nobody reads its catalog and its hasher never
  runs. The status's `catalog.queued` counts these entries too.
- The hasher (`hasher::run`, every 60 s, the first pass after 60 s, only
  while this node serves and is not paused) hashes one file at a time at
  40 MiB/s: stat → hash → stat, a file that changed meanwhile waits for the
  next pass (`HashPass::changed`); a missing or unreadable file loses its
  entry; a path no row names is pruned (a renamed song). A pass is logged at
  INFO when it hashed, found changed or pruned something, or the missing
  count moved. SNV's first pass over ~115 GB takes ~50 min.
- `throttle::wait_for` keeps an average rate and pauses at most
  `MAX_PAUSE` (2 s) at a time, never reached at the rates in use: a stall or
  a wrong rate never hangs a transfer, a hash, or a test (the mutation gate
  reads a hang as a failure).

## Queued jobs (`peer::queued`; ROZHODNUTÉ 6022851957 point 2)

- A job is queued when this node's own worker would take its row NOW, read
  with the worker's own predicate, never a copy:
  - download: `downloader::DOWNLOAD_DUE` (`fetch_next_unprocessed`'s: not
    downloaded, active playlist, retry due);
  - lyrics: `lyrics::queue_sql::queued_where`, buckets 1–3 of the lyrics
    queue (manual, null, stale; bucket 4, the full-mix upgrade, already
    serves lyrics at the current version), only while
    `lyrics_worker_enabled` is on and this node's paid AI too (#229 item
    C), and never for a video the catalog will
    not serve lyrics of (the dub rule above: any row dub-requested or
    Live-Translate). Also, while `stem_worker_enabled` is on, a row those
    buckets take once its own recheck time has come
    (`queued_later_where`, its recheck ignored) whose stems are queued
    here (`STEM_ELIGIBLE_PRED` on the same row; a running stems job's row
    still matches it): a new song's lyrics wait for its stems
    (`WaitingForStems` puts the row back for 10 min,
    `record_lyrics_wait`), and the worker WILL take it once they are done.
    Before (PP audit), SNV listed no lyrics job for most of the stems' run
    and PP read "nobody has it". Stems that are done, unsupported, in a
    failure backoff or impossible (no audio) are no such wait. The window
    between the stems done and the lyrics' recheck (≤ 10 min) stays
    unlisted: PP waits through it because SNV has the song (below). A row
    whose recheck is a lyrics FAILURE backoff (up to 24 h) is listed too
    while its stems are queued (it will be taken, later): a peer then waits
    up to its 2 h bound. Two queries, merged and sorted, each id once;
  - stems: `db::models_stems_priority::STEM_ELIGIBLE_PRED`, only while
    `stem_worker_enabled` is on.
- A change to a worker's queue changes what the catalog announces: keep the
  shared predicate the one truth. The lyrics queue's predicates live in
  `lyrics/queue_sql.rs` (`reprocess.rs` is near the cap): ONE text builds
  `LYRICS_ELIGIBLE` and `LYRICS_DUE` (a `macro_rules!` + `concat!`),
  `LYRICS_NOT_PARKED`, and buckets 1–3's conditions written once for
  `queued_where` and `queued_later_where`; the selector's buckets read
  `LYRICS_DUE` / `LYRICS_NOT_PARKED` from there.
- One entry per kind the job makes (`Job::makes`), `started_at: null`.
- A node waits on a peer's queued entry exactly as on a running one
  (`peer::decide`, bounded at 2 h), and only on its own listed peers'.

## The peer API (`peer::api`)

- `GET /api/v1/peer/catalog[?since=<RFC 3339>]`, `GET
  /api/v1/peer/videos/{id}`, `GET /api/v1/peer/artifact/{id}/{kind}`,
  and (#355) `PUT /api/v1/peer/playlist-fx`: a peer's playlists' sound
  (PP's volume + EQ, stored as profile `pp`, and #389 PP's global
  presentation gain on the receipt; `peer::playlist_fx_receive`,
  its body `peer::playlist_fx_wire`, the sender `peer::playlist_fx_push`
  on the node whose `peers` lists `snv`, through `PeerClient::put_json`).
  The ONE route a node PUSHES to instead of reading: SNV lists no peer, so
  it can never fetch PP's set. Same guard, same 404 / 401 / 503 contract
  (PP waits the 503's `Retry-After`). It is the first WRITE the peer key
  grants. PP's post-deploy subset gates the push ("PP pushes its playlist
  sound to SNV through Cloudflare", `fxPushFailures`). The whole mechanism
  is in `playlist-audio.md` "#355".
- The guard (a `route_layer`, in this order): 404 when this node does not
  serve (no name, no key, or settings that do not hold, WARNed); 401
  without `X-SP-Peer-Key` = this node's `peer_api_key` (sha256 digests
  compared; WARN with the path, never the key); 503 `Retry-After: 600`
  while `peer_transfers_paused` or #230's background hold (on EVERY route,
  the design record 6032086364; after the key, so a caller without it
  learns nothing), `x-sp-paused: operator | background-hold` naming which
  (`Exchange::pause_reason`, `background-hold.md`). Every
  answer is `Cache-Control: no-store`. On the public path Cloudflare Access
  is in front as well (a service-token policy, MAIN SESSION OPS).
- `videos/{id}` = `wire::PeerVideo {metadata, duration_ms, lyrics:
  PeerLyrics {source, pipeline_version, alignment_model, reference,
  translation_version, translation_gender}}` (`catalog::peer_video`): the
  first titled row's metadata, the duration of the first row that has
  one, the served lyrics row with the catalog's dub rule. 404 unknown, 400
  a bad id. The download, lyrics and repair hooks adopt from it;
  `PeerClient::video` refuses a row of another video than the one asked.
- `artifact/{id}/{kind}`: 404 for an unknown or absent kind (a dubbed
  video's lyrics too), 400 a bad id; files through tower-http `ServeFile`
  (Range → 206, HEAD, 416) in a body throttled to `peer_serve_max_mbps`
  (`throttle::throttled`), per response: phase 1 has one asking peer, which
  sends one transfer at a time (plus, at a deploy, PP's small transfer
  probe); a node-wide cap is for a second peer
  (phase 2). The `metadata` kind answers
  `PeerMetadata::to_bytes` as `application/json` (its sha is the catalog's).
- SNV's post-deploy gate `e2e/post-deploy-peer-serving.spec.ts` needs no
  key: the status says node `snv`, settings that hold, serving, catalog
  files > 0; `GET /api/v1/peer/catalog` WITHOUT the key answers 401, no
  body, `no-store` (a 200 would be the SPA: no peer API). If it reddens
  after a settings change, read `/api/v1/exchange/status`'s `config_error`
  first. SNV's identity was set once by the main session through the secret
  channel (#229 comment 6031719797).

## The peer client (`peer::client`, `peer::fetch`)

- Redirects are NEVER followed: Cloudflare Access refuses a bad or missing
  service token with a 302 to its login page (`auto_redirect_to_identity`),
  and the login page answers 200. Status → `PeerError`: 3xx/403
  `AccessRefused`, 401 `KeyRefused`, 404 `NotFound` (for a catalog: the
  API is off there), 503 `Paused`, other non-2xx `BadResponse`; a transport
  error is `Unreachable`: its cause chain (connect, DNS, TLS, timeout)
  without the URL (a TLS name mismatch names the peer's host, as the status
  does). `NotYet` is local: this node cannot tell yet whether a peer's copy
  fits it (`peer::audio`). No error text holds a key.
- Every GET carries `X-SP-Peer-Key`, plus `CF-Access-Client-Id/Secret` for a
  peer with a token. Timeouts: 10 s connect, 60 s between two reads, 30 s
  for a whole catalog or video row (an artifact has no total bound).
- Bodies are bounded (catalog 32 MiB, video row 64 KiB) and parsed into the
  typed wire structs (never `serde_json::Value`); a parse error names only
  line and column. A catalog is `Catalog::sanitized`.
- A good catalog is cached 60 s (`fresh`, `PeerClient::catalog`); a failed
  read is not cached; `read_catalog` reads now and records the peer's
  `LastRead`.
- An artifact → `<cache>/peer/<yt>_<kind>_<sha16>.part` (`fetch::part_name`;
  another part of the same video and kind, an older copy's, is dropped):
  resumed with `Range: bytes=N-` (a 206 must start at N, else the part is
  dropped; a 200 restarts it), never past the catalog's size (one byte over:
  dropped), sha-checked at the end (a mismatch drops the part AND the
  cached catalog); a short body keeps the part for the next attempt. One
  transfer at a time per peer (`PeerClient::slot`; only the transfer probe
  skips it, `fetch_unslotted`); `Exchange::fetch` refuses while paused. The adopters rename the verified part into place
  and fetch one job's artifacts from ONE peer (`FetchPlan` = one peer):
  two fetches of the same video and kind from two peers would drop each
  other's part. A failed adoption keeps a verified part: the next attempt
  does not transfer it again, and does not hash it again either while its
  size and mtime are the ones this process verified (#307,
  `PeerClient::verified`, in memory, at most 256 parts, then it starts
  over; `part_hashes` counts the real hashes); a changed or unknown part
  is hashed as before. Like `peer_hashes`, it trusts size + mtime: only an outside overwrite
  at the same size within one NTFS 100 ns tick would slip through.
- The Cloudflare Access service token for PP is MAIN SESSION OPS (plan task
  5.3 step 8, pending the owner on 7.10.2026, #229 comment 6031719797):
  until it exists the probe of `https://sp.newlevel.media` answers
  `AccessRefused(302)`, and PP's post-deploy subset fails naming the
  missing token (below).

## PP deploy (`deploy-pp.yml`)

- PP gets main releases only: `workflow_run` of CI on `main` (green, push,
  and still main's tip) or an explicit `gh workflow run deploy-pp.yml -f
  ci_run_id=<CI run>` (a dev build, or an older release, at PP only on
  purpose). Both go through `scripts/pp_deploy_pick.py`: a completed, green
  `push` run of `CI` (`.github/workflows/ci.yml`) in this repository, else
  the `resolve` job fails and nothing touches PP. Both triggers need the
  workflow on `main` (the default branch).
- resolume-snv away (#325, the owner 29.11.2026: "a pp ti na teraz
  nestaci"): its runner is off, so a dev run's SNV deploy stays queued and
  the run never ends green. Then: push dev, wait until `Gate` is green and
  only "Deploy to win-resolume" is queued, cancel the run (no runner took
  the job, so nothing was touched), and dispatch the DEV workflow file:
  `gh workflow run deploy-pp.yml --ref dev -f ci_run_id=<run> -f
  snv_away=true`. `pick_snv_away` takes it only as a cancelled dev run on
  its FIRST attempt (a re-run's job list hides an earlier attempt that may
  have failed on SNV: push again, never re-run), with Gate and both builds
  `success`, every other job `success` / `skipped`, the SNV deploy
  cancelled with no runner and no step (an unserved job reads `runner_id`
  0 or `null`, `steps: []`; a missing field is refused), its E2E never
  run, and every job read (`total_count`). It warns that SNV was not
  tested. Never for main: its required SNV checks stay, so the release PR
  waits until resolume-snv is back and green. Cancel the queued run in any
  case: left alone it deploys the moment resolume-snv powers on.
  - PP's suite then ends RED by design, never green: `sp.newlevel.media`
    is SNV's own tunnel, so exactly three tests fail while SNV is off —
    "PP reads SNV's catalog live through Cloudflare", "PP pushes its
    playlist sound to SNV through Cloudflare (#355)" and "PP transfers a
    real artifact from SNV through Cloudflare". They are NOT skipped (a
    test whose dependency is down fails). Read the job's list: every other
    test must pass, a fourth failure is a real one, and the deploy is
    reported as "red, those three expected", never as a green gate. Once
    SNV is back, re-dispatch or run them again: only then are they proven.
- GitHub fires `workflow_run` `completed` for EVERY attempt of a run. A
  re-run of an OLDER main CI run (the SNV restart recipe, `gh run rerun
  --job <Deploy>`, ci-workflows.md) is skipped: its `head_sha` is not
  `github.sha` (for a workflow_run event, main's last commit). A re-run of
  the LATEST main run does re-deploy PP with the same build: that is also
  how a failed release attempt reaches PP. A re-run of an OLD deploy-pp
  run keeps its original event and `github.sha`, so it passes that test
  again: the deploy job's check step therefore reads main's LIVE tip
  (`GET /repos/…/git/ref/heads/main`, which builds no diff) before anything
  stops and fails when the release is no longer it (fail closed: every
  event but a dispatch is checked). Never re-run an old deploy-pp run;
  dispatch the build PP should get. Such a re-run is evaluated with its
  original payload, so it also takes the `deploy-pp` group and can push a
  release pending there out before it is refused: dispatch that release
  again then.
- Its own concurrency group `deploy-pp` (an offline PP runner never blocks
  CI), never cancelled half-way. Only a run that really deploys takes it:
  GitHub keeps one PENDING run per group and cancels the one already
  pending, so a CI run on main that failed, was cancelled or is no longer
  main's tip (each starts this workflow too, which then skips) gets a group
  of its own and can never replace a release waiting there. The group's
  condition is the `resolve` job's `if:`, pinned equal by the guard test.
  Real deploys do replace each other while pending: a newer release, or a
  dispatch, replaces the one waiting (the newest wins; dispatch the one you
  need again after it).
- Runner: label `resolume-pp` ONLY (`RUNNER_LABELS=self-hosted,windows,
  resolume-pp` for `scripts/setup-runner.ps1`, which refuses `resolume` on
  `RESOLUME-PP`); it must never carry `resolume` (SNV's jobs would land on
  PP). No other workflow names `resolume-pp`, and every other self-hosted
  job names `resolume` (the guard test), so none can land on PP.
- The deploy downloads the run's `tauri-installer` + `dist` and checks them
  (one installer, an `index.html`), the box (`COMPUTERNAME` must be
  `RESOLUME-PP`: a runner that carries `resolume-pp` by mistake never stops
  or installs anything), the release (still main's live tip, above) and
  the app's task (`MediaPlayer`, or phase 0's `SongPlayer` before the
  cut-over, #361; the installer's product read from its file name) BEFORE
  it stops anything: each failure leaves PP running. The always() Start step and the `e2e-pp` job check
  the box too, so a wrong box is never touched at all. Then: stop (the task instance first, then the process,
  port 8920 free; its own
  5 min step bound; #361: both names' task instances and processes, each
  by its exact name), install `/S` (exit
  code read; a 10 min step bound), copy `dist` into the installed
  product's dir, move PP to that product (#361, `ci-workflows.md` "#361":
  `scripts/product-cutover.ps1 -CopyTask`, a child process, 5 min bound),
  apply the production PC (#361 review: once the install worked, also
  after a failed cut-over:
  `if: ${{ !cancelled() && steps.install.outcome == 'success' }}`)
  profile (#255 lane 2: `scripts/setup-prod-pc.ps1` in a child process, a
  5 min step bound; `prod-environment.md` "The setup script"; PP holds the
  whole profile, so it plans nothing there), start the task, check the
  version. The step bounds turn a hung stop, installer or profile run into
  a plain step failure within minutes, so the Start step below runs.
- "Start SongPlayer" is `if: always()` (the one step that may be): after a
  failed install or profile step, or a cancel, it starts the task again (a no-op when nothing
  was stopped) and waits up to 90 s for the process and
  `/api/v1/status`, else it fails on its own ("did not come back - the wall
  may be dark"): "Health checks" is skipped once a step failed. Whether a
  job TIMEOUT runs `always()` steps is not verified on this runner. It
  starts the task `MediaPlayer`, else `SongPlayer` (a cut-over that did
  not run or failed leaves the old task AND the old install). No
  deploy step writes PP's DB or settings, the ACL or a
  firewall rule (phase 0 owns them), nor the task but ONCE (#361): the
  cut-over registers `MediaPlayer` as a copy of phase 0's `SongPlayer`
  task (user, logon type, run level, triggers, settings kept; only the
  action moves to the new exe) and unregisters the old one; the profile step sets only system
  settings (firewall PROFILES off among them, as the environment gate
  already requires). The server itself does: the new build's
  first start runs its migrations, the gate's presses and restore cut save
  the program source, and a song the pressed playlist starts is recorded in
  `play_history` (it weighs the next pick), as on any press.
- PP is often off. A job queued on an offline self-hosted runner fails after
  24 h; `ci.yml` keeps `dist` 5 days (as `tauri-installer`), so once PP is
  on, `gh workflow run deploy-pp.yml -f ci_run_id=<the newest green main CI
  run>` redoes it within 5 days (never the re-run button of the failed
  deploy-pp run: refused once main moved on); later, the next release
  brings PP up to date.
- Post-deploy at PP: `post-deploy-pp.config.ts` = `post-deploy-pp.spec.ts` +
  `post-deploy-max.spec.ts` (needs Node.js at PP). Not serial: a missing
  Cloudflare token must not hide the playback results.
  - the version in the DOM, a clean console;
  - PP's identity and its peer (`peer-probe-gate.ts::peerSetupFailures`):
    `node_name` `pp`, settings that hold, a peer `snv` with its key at
    `https://sp.newlevel.media` (that host exactly, TLS, the default port)
    with a Cloudflare Access token — a peer without one fails naming
    `cf_client_id + cf_client_secret`;
  - the live probe (`probeFailures`): the read worked, the catalog lists at
    least one artifact;
  - the real transfer (`transferFailures`, `POST
    /api/v1/exchange/probe/transfer`, a 6 min test bound): SNV's smallest
    file artifact arrived whole (the catalog's byte count) with the
    catalog's sha256, through `https://sp.newlevel.media`; a refusal, a
    metadata or empty artifact, a short transfer or another sha fails it,
    naming the cause;
  - a playlist pressed through the facade plays on program (health
    `Playing/Playing`) and SP-program has a receiver (an NDI receiver of
    `SP-program` must exist at PP, else this is red on every release). The
    scene comes from SongPlayer's own scene catalog
    (`pp-scenes.ts::pickPlaylistScene`: an active, not refused, not Dabing
    playlist with a normalized video; among those `pickBaselineScene`:
    `sp-slow`, else an `sp-*` but `sp-fast` / `sp-warmup`, else a non-`sp-`
    one, else the first — `sp-fast` or `sp-warmup` when only they are
    left), never from the facade's list: that list is cg OBS's, forwarded,
    and PP's cg OBS has no `sp-*` scene;
  - a manual scene pressed through the facade lands as "OBS manuál"
    (`manualCutLanded`: source -1, cut for that scene, `cg_forward ok`; a
    scene name is compared as the server records it, its first 64
    characters, `recordedScene`). The
    scene (`pickManualScene`, #229 ROZHODNUTÉ 11.11.2026) is the repo
    variable `PP_MANUAL_SCENE` when cg OBS has it (it must then be a manual
    scene, else the test fails saying why), else the scene cg OBS already
    has on program when that is a manual scene (nothing changes on cg OBS),
    else the first manual scene in cg OBS's list; the pick and why are
    logged (`[#229 pp] manual scene: "<scene>" — <why> (cg OBS on
    "<scene>")`), so a renamed or deleted `PP_MANUAL_SCENE` (PP's `test`,
    gone by 11.11.2026, run 43001397048) no longer fails the deploy. Never
    `Blank` in any case (#245: a facade press of it is SongPlayer's own
    black, source -2, cg OBS told nothing, so it can never land as "OBS
    manuál" even when cg OBS has a scene of that name; PP's variable said
    `Blank` until 12.10.2026 and its gate polled 15 s for nothing). Only a
    cg OBS with no manual scene at all fails, naming its scenes. The spec reads cg
    OBS on `OBS_WS_URL` (:4455). Precondition (nothing checks it): that
    scene must not itself show `SP-program` (an NDI `… (SP-program)`
    source), or cutting to "OBS manuál" loops the program into itself on
    the wall.
  - `afterAll` puts SP-program back on the source it had before the tests
    with a dashboard cut (`POST /api/v1/program/cut`, which tells cg OBS
    nothing), only while the program is still what the gate left
    (`programRestoreTarget`): the latest recorded switch
    (`remote.last_remote_cut`) is the gate's own last press (its scene,
    recorded at or after the instant the gate sent it; the runner and
    SongPlayer share PP's clock). A press that switched is the gate's
    wherever it landed: every switch through SongPlayer replaces
    `last_remote_cut`, so nobody moved the program since (12.10.2026: a
    press of "Blank" landed on SongPlayer's own Blank, -2, not the predicted
    "OBS manuál" -1, and the old "on that press's source" check left PP
    silent for 2 h). When that last press was refused (a keep: the NDI
    input inactive, cg OBS refusing) the program must be on the source of
    the press before it (an operator's cut between the presses is kept), so
    a refused manual press never leaves the test playlist on air. A test
    never leaves the program silent: the owner watches SoundGrid by ear. A playlist start
    source is re-kicked to its next song, as at SNV. cg OBS goes back on
    its own scene only when the manual press moved it and it is still there
    (`cgRestoreTarget`), through the facade when SP-program stays on "OBS
    manuál" and that scene is a manual one (so SongPlayer names the program
    by it again), else on cg OBS directly (`cgRestoreVia`). An operator's
    press meanwhile is kept on both. Nothing on program at the start
    (`source` null): nothing to cut back to, the gate's last cut stays on
    air and persisted.
  - The live probe reads SNV, and SNV's own pipeline may be restarting
    SongPlayer at that moment (main's E2E, then the post-merge dev push on
    SNV's single runner): a red probe right after a release is checked
    against SNV's deploy timeline before anything at PP.
  - #266: the live preview of the playlist ON PROGRAM decodes video and
    audio (`post-deploy-pp-preview.spec.ts`, the `edge` project, Edge as
    PP has it; `preview.md` "#266"). Nothing on program at PP ("OBS
    manuál", Blank) or the playlist on program paused FAILS it, naming
    why: the gate never presses a scene or ▶ itself.
- "produkcia beží" at PP:
  - `gh workflow disable deploy-pp.yml` first: no new run starts; also
    cancel any deploy-pp run already pending or queued (`gh run list
    --workflow deploy-pp.yml --status pending` / `--status queued`, then
    `gh run cancel <id>`: whether a disable stops a run already pending in
    the group is not verified);
  - a run in flight: cancel it while it is still in `resolve`, the
    downloads or "Check the build"; once "Stop SongPlayer" ran, let the
    deploy job finish (~2 min; a cancel there still starts SongPlayer, but
    may cut the installer half-way);
  - `e2e-pp` starts on the same runner within seconds. Its first scene press
    comes only after its checkout, `npm ci`, the Playwright install and the
    MAX test (~1–2 min): cancel in that window. A cancel mid-suite sends
    Playwright Ctrl+C, then a kill ~7.5 s later, so `afterAll` may run only
    in part or not at all: the program may stay on the test playlist (and
    it is persisted) until the operator's next press;
  - touch nothing else at PP. After "event skončil": `gh workflow enable
    deploy-pp.yml`, then dispatch the newest green main CI run if a release
    landed meanwhile.
- Security: PP and SNV are self-hosted runners of a PUBLIC repository. The
  repo's fork-PR approval policy must be `all_external_contributors`
  (`gh api -X PUT repos/zbynekdrlik/songplayer/actions/permissions/fork-pr-contributor-approval
  -f approval_policy=all_external_contributors`; it read
  `first_time_contributors` on 7.10.2026), set BEFORE the PP runner is
  registered (MAIN SESSION OPS, #229 lane 6), so no outside contributor's
  workflow runs on either box without approval.
- A DB copied SNV → PP carries SNV's `node_name` / `peer_api_key`: PATCH
  PP's `node_name=pp` and `peer_api_key=""` before that DB's first start.
- Guards: `scripts/tests/test_deploy_pp_workflow.py` (the triggers, the
  main-tip rule, the label both ways (every other `runs-on` a one-line
  literal), the group, the order, the step bounds, `always()` on Start only
  and its wait, nothing of PP's setup touched, `dist` 5 days, SNV ignoring
  the PP subset) and `scripts/tests/test_pp_deploy_pick.py` (Eval
  Checks pytest; the script is in both ruff lists); the pure e2e helpers in
  the mock suite (`peer-probe-gate.spec.ts`, `pp-scenes.spec.ts`).

## Ask first (`peer::decide`, `peer::ask`, V30)

- `decide` (pure), the first case that applies: a peer holding EVERY
  needed artifact (`Job::needs`) at a version this node takes → Fetch
  (even after 2 h); waited ≥ `MAX_PEER_WAIT` (2 h) → Local; a peer
  announcing a job (running or queued) that makes those kinds → Wait
  (`PeerRunsIt`); a job that waits while a peer has the song
  (`Job::waits_while_a_peer_has_the_song`: the lyrics alone) and the listed
  peer this node took the video's audio from (`decide::SongFrom`, the
  `peer_fetches` audio record's node and sha256, `Exchange::song_from`)
  still listing that very audio (`decide::song_holder`, review round 2:
  the sha too), or announcing the video's audio (a queued or running
  download: re-hashing it after a rename, ~70 s unlisted, review round 8)
  → Wait (`PeerHasTheSong`, same bound); a peer whose catalog
  could not be read (an outage, a refused key or token, its API off) →
  Wait, same bound; else Local (`NobodyHasIt`: nobody has or makes it, and
  for the lyrics the peer they took the song from does not list it). No
  peer → Local, no read. `ask` reads `song_from` only for a lyrics job
  whose result does not already stand in for a peer's copy; one that
  stands in is decided with its 2 h bound spent (below).
- `Exchange::ask(job, youtube_id)`: settings that do not hold → Local
  (WARN); not asking (no node name or no peer: SNV in phase 1) → Local with
  no network and no DB write; else the peers' catalogs (cached 60 s), the
  wait so far, `decide`. Local returns `Local(JobGuard)`: the job is
  announced in this node's catalog while the hook holds the guard. A Wait
  records its start (`peer_waits`, the FIRST start kept).
- Every job that runs here after a peer read goes through
  `Exchange::run_here`: it ENDS the job's wait (`Exchange::end_wait`),
  forgets the `peer_fetches` records of what the job makes
  (`forget_origins`, the audio guard below), drops a stand-in of it
  (`peer::standin`; the caller records a new one when what it makes
  stands in for a peer's copy),
  drops the parts a fetch of it left, then announces it (a later ask never
  inherits an old start and its spent bound). One exception: a lyrics job
  that stands in for a peer's copy runs here through
  `Exchange::run_here_standing` (its ask, its hand-off and a fetch given
  up): only the fetch records, the parts and the announcement, neither the
  wait nor the stand-in touched, so a spent bound its hand-off left
  survives a pick that meets no peer copy and a run put back runs here at
  once, never a fresh 2 h (review rounds 5–7). The hooks' own Local paths use
  it too (an operator's lyrics ask, nothing newer, a fetch that kept
  failing, another audio). The no-peers and bad-settings paths only announce
  (`ask` writes nothing; the download hook then forgets the pair's
  records, below): a wait recorded before
  the settings went bad survives them, so the first ask after the fix may
  run the job here at once (its bound already spent). Accepted.
- A fetch refused by this node's own pause logs at DEBUG (it recurs for
  every row on every tick while the pause lasts); other fetch failures WARN.
- Rechecks back off (`recheck_after`): a quarter of the wait so far, 2–20
  min, never past the bound, at least 1 min. A failed fetch
  (`Exchange::fetch_failed`) counts as waiting and WARNs (`exchange: a
  peer's copy was not taken - asking again later`); a Fetch still
  wins after the bound, but a fetch that KEEPS failing does not: once the
  job has waited the bound (`decide::gives_up`), `fetch_failed` answers
  `None` and the hook runs the job here (`Exchange::after_failed_fetch`;
  a refused track, a peer that keeps answering badly). One exception
  (`decide::after_failure`): a fetch refused by THIS node's own pause
  (`peer_transfers_paused`) rechecks every 5 min (`PAUSED_RECHECK`) and
  never gives up: the pause is about this node's bandwidth, and heavy local
  work in its place would defeat it.
- A wait on a peer's announced job ignores versions: after a dev-only
  bump of `LYRICS_PIPELINE_VERSION` / `STEMS_VERSION` / `MEDIA_VERSION`
  at SNV, PP (on main) can wait up to 2 h for a job whose output it will
  not take (`kind::acceptable`), then runs it. Bounded, and such bumps are
  rare (the lyrics one owner-gated); carrying a version on `CatalogJob`
  is a follow-up candidate.
- A wait whose row was dropped meanwhile (a song removed from a playlist)
  stays in `peer_waits` until the daily `peer::leftovers` pass (#261, the
  shared daily timer, `Job::PeerLeftovers`): it drops the `peer_waits` /
  `peer_fetches` / `peer_standins` of a video NO row has (any playlist),
  and every `peer_hashes` entry whose path names no row's YouTube id (a
  coincidental match only keeps an entry; an empty id never counts). Until
  then a later ask of the same video inherits its spent bound and runs the
  job here at once. A record whose video still has a row is never touched.
  No statement scans a table per row of another (review round 1 measured
  10 s of a held write lock at 4 000 rows / 20 000 hashes, past the 5 s
  busy timeout): the records' `NOT EXISTS` uses V43's
  `idx_videos_youtube`; the hashes are decided in Rust
  (`leftovers::names_a_video`, the ids and the paths read once) and each
  orphan deleted by its own `remove_hash`.
- `Exchange::fetched` ends the wait and records each artifact's origin in
  `peer_fetches` (node, version, sha256; `source = peer:<node>` in the INFO
  `exchange: done with a peer's copy`). The row's `metadata_source` /
  `lyrics_source` keep the PEER's real values (they drive
  `REPAIR_QUEUE_WHERE`, `alignment_model_for_source`, the ★ marker); never
  write `peer:<node>` into them.
- #229 item C (`paid-ai.md`): while this node's paid AI is off, a job
  that calls it (`Job::paid_ai`: the lyrics) never runs here.
  `Exchange::may_run_here` is asked at every "run here" (`ask`'s Local,
  no-peers and bad-settings paths → `Ask::Held`; the hooks' operator ask,
  nothing newer, another audio, a stand-in past the bound, a failed fetch)
  BEFORE the run's own records, and the row is held (`Exchange::hold`:
  30 min, no attempt, nothing recorded about a run here: the wait, a spent
  bound and a stand-in stay). A peer's copy is still taken, a peer's job
  still waited for; a failed fetch of a held job waits with no bound (no
  give-up WARN). `peer::queued` announces no lyrics queued while off.
- Each hook returns `PeerStep`: `Done` (the artifacts are in place and
  recorded), `Deferred` (the row's own recheck column moved, NO attempt
  counted, `Exchange::defer`: `defer_download` → `next_attempt_at`,
  `defer_stems` → `stem_next_attempt_at`, `record_lyrics_wait` →
  `lyrics_next_attempt_at`),
  or `Local(Option<JobGuard>)` (`None` = no exchange wired, a unit-test
  worker). A worker with no exchange (`with_peer` not called) runs as
  before.

## The download job (`peer::download`, the `DownloadWorker` hook)

- `process_next` → `peer::download::first` right after the row is picked:
  Done → `processed:<id>` + return true (no `downloading:` event); Deferred
  → return false; Local → the yt-dlp path, announced until `process_next`
  returns.
- The pair is fetched first, then named after THIS node's title: a local
  `manual` correction, else the peer's title when it is a provider's or an
  operator's (`adopted_title`: metadata version ≥ 1, a song, the label this
  node writes — `manual` stays `manual`, a peer's operator correction is
  final here too), else the title parser's, marked for the repair
  (`metadata::parser_for_repair`; #229 item A: the peer holds this very
  song and names it too, so no provider — paid AI — is asked here; the
  hook takes no provider chain). A failed fetch never calls a provider. Recorded by `record_download` (the local
  path's own, #136: it re-reads a correction made meanwhile, and answers
  the title it recorded); a peer's title is recorded in `peer_fetches` too
  (kind `metadata`, `download::record_title`, the repair's own), only when
  it is the title `record_download` wrote (`written_title`). Rows of one
  video share files by name (#136), so a final name may hold another row's
  file: the VIDEO is renamed first, and when it cannot take its name (that
  row's video open in a player) nothing is touched and both verified parts
  stay for the next ask (no transfer; not hashed again while unchanged, #307); when the audio then cannot
  take its name, a video this attempt placed goes back into its part, a
  video that was there stays.
- `Exchange::run_here` drops the parts of the job's needed kinds
  (`drop_job_parts`): a job that runs here (2 h bound, a fetch that kept
  failing) leaves no orphaned part in `<cache>/peer/`. #261: any part 7 days
  unchanged goes with the daily cache sweep (`cache-sweep.md`).
- The LOCAL download's "video rename failed" branch
  (`downloader/mod.rs::place_video`, the #229 follow-up lane) deletes the
  normalized audio only when no row records it (`cache::recorded_by_a_row`,
  read and deleted under `cache::SONG_FILES`; a failed read keeps it):
  the local download normalizes into the very name every row of the video
  records (`song-files.md`).
- Known limits (decision 6039426543 point 5: documented, revisit when PP
  runs live): `peer::stems::adopt` has no rollback when the instrumental
  cannot take its name after the vocals did (rare: the stem readers share
  delete); `models_peer::adopt_lyrics` is two UPDATEs, not one transaction
  (a failed second one leaves the row's old ★ and translation version); a
  failed catalog read is not cached (no negative cache), so while a peer
  is unreachable every ask reads it again, each bounded by the 10 s
  connect timeout. The audio guard's on-demand hash (below) has no
  single-flight: PP's stems and lyrics workers may hash the same audio
  at once (two reads at the hasher's rate), and on a serving node an
  entry it stores for an audio the catalog does not list (not the
  video's lowest row) is pruned by the next hasher pass, then taken
  again when asked. The waits' limits are under "Ask first" above.
- `downloader/` is out of the mutation gate: the logic stays in `peer/`,
  only the hook lives in `downloader/mod.rs`; its tests are `mod_tests.rs`
  (moved out for the cap) + `mod_tests_peer.rs` (tools missing on purpose:
  an attempt counted = the local path ran).

## Stems, lyrics, metadata repair (`peer::{stems, lyrics, repair}`)

- Stems: the hook runs after the kill switch, the dub and wall defers, the
  pick and the terminal skip, and BEFORE the venv's `return` (the plan's
  decisions): a node with no lyrics venv that ASKS its peers still takes a
  peer's stems (the venv WARN fires once); a row that would run here is then
  put back for `INPUT_MISSING_RECHECK` (10 min, no attempt), so the rows
  behind it reach their peer step too. A node that asks no peer (SNV) or a
  worker with no exchange stops at the missing venv as before #229
  (`no_venv_asks_peers`): no pick, no defer. Before a fetch, `song_input::job_input`
  re-reads the song's audio: none on disk → deferred with no attempt and
  nothing transferred; then the audio guard (below). The parts are renamed
  under `stem_paths(<the audio
  the row records AFTER the transfer>)`, read under `SONG_FILES`, then
  `mark_stems_done`. `song_input_tests.rs` pins the order after the hook.
- The audio guard (`peer::audio`, the #229 follow-up lane): a peer's stems
  and lyrics (★ or base tier: every track's line timings were measured on
  the peer's audio) are taken only when this node's audio IS the peer's,
  the pure `decide::same_audio` over the audio the peer lists
  (`FetchPlan::peer_audio`: its sha256 and size, read by `ask` from the
  same catalog as the decision, `decide::listed_audio`) and what this node
  has (`decide::OwnAudio`):
  - `peer_fetches` records the video's audio as fetched from that peer at
    that sha, AND the row's CURRENT audio file has that size (the record is
    per video, the audio per row: a row whose audio is a local encode under
    another title's name is not vouched for);
  - or this node's own hash of the row's current audio is that sha.

  The record is read FIRST: it reads no file, so an adopted song costs no
  audio read. Only when it does not vouch is the audio hashed
  (`Exchange::audio_sha`): its `peer_hashes` entry while that still holds
  (`HashEntry::holds`, trusted as the catalog trusts it), else hashed NOW
  at the hasher's rate and stored as the hasher would
  (`hasher::hash_unchanged`, shared with the passes). PP in phase 1 runs
  no hasher, and the audio phase 0 copied from SNV carries no fetch
  record: without the on-demand hash no copied song could take SNV's
  work.

  `Exchange::unless_peers_audio` runs it on `Ask::Fetch`, with the row's
  id, before any transfer (stems: after `job_input`, so a row with no audio
  on disk is still deferred with no attempt), and answers the step the
  hook returns instead:
  - another audio → the job runs here (`run_here`, INFO `exchange: the
    peer's copy is made from another audio than this node's`): a song this
    node downloaded itself (nobody had it within 2 h), or a peer that
    downloaded its song again since;
  - another audio while the job may NOT run here (#304: the lyrics with
    paid AI off, PP) → this node takes the PEER'S SONG first
    (`Exchange::take_peers_song`, `peer/song_swap.rs`), else held as
    before: the peer's video + audio (`decide::holds(Job::Download)`, its
    audio = the plan's `peer_audio`, else held) fetched as sha-checked
    parts, swapped under `SONG_FILES` over the names the row records (the
    names never change, so no rename / re-link of the set; the old files
    linked under their first free set-aside name `<name>.replaced`
    (`cache::free_set_aside_name`, never `.prev`, the video upgrade's
    rollback source: a leftover is the self-heal's WARN and the sweep's
    30-day `replaced`) until the placed sizes match the catalog, put back
    on any failure, a placed video back into its part); held as well
    while the row's files changed since the fetch began (names AND each
    file's size / mtime: an upgrade or repair in place) or a stems
    separation of the song runs (`stems::progress::in_flight`, its
    `mark_stems_done` would record old-audio stems); then
    `record_origins` (video + audio), the audio's `peer_hashes` entry (the
    catalog's sha at the placed size / mtime), `format::record(None)`, the
    V35 upgrade record of the replaced video cleared (no rollback puts the
    old video back), and this node's stems of the OLD audio deleted with
    its `{yt}_stemsep` resume dir, their stem records
    forgotten and every row of that audio that recorded them
    `requeue_lost_stems` (the stems job then takes the peer's: the same
    audio now). The hook then takes the copy in the SAME pick
    (`unless_peers_audio` answers `None`). Bounded: once swapped the
    record vouches (`Same`), so it repeats only when the peer's audio sha
    changes; a row with no video or audio recorded, a peer listing no
    pair, a moved row or a refused name (a player holds it) = the 30-min
    hold, the parts kept (no re-transfer). INFO `exchange: this node's
    audio is not the peer's - the peer's video and audio replace it`.
    Paid AI on, the stems hook and SNV (no peers): unchanged. Tests:
    `song_swap_tests.rs`, `held_tests.rs::another_audio_with_no_song_of_the_peers_to_take_is_held`;
  - this node cannot tell yet → waited for like a failed fetch
    (`after_failed_fetch` with `PeerError::NotYet`, no attempt, within the
    2 h bound), never decided on a guess: the peer lists no audio of the
    video right now (a rename there not hashed again yet: the stems or
    `{yt}_lyrics.json` can still be listed), no audio of the row is on
    disk here (the lyrics hook; the stems hook defers that before), or
    the record does not vouch and the audio cannot be hashed now (it
    changed meanwhile, a rename here; or it cannot be read): only a
    computed sha that differs runs the job here;
  - this node's transfers are paused → checked FIRST: nothing is read or
    hashed, the job waits the pause out like a refused fetch (5 min
    rechecks, never gives up).

  Keeping the fetch record truthful:
  - the download hook forgets the pair's records
    (`Exchange::forget_origins`, `models_peer::forget_fetches`) on EVERY
    Local it answers, the no-peers and bad-settings paths included (they
    never go through `run_here`): a download here writes this node's own
    audio under the names a fetched pair had. The title's record stays
    while this node's title is still that copy (#269, "The titles follow
    the peer's" below). On SNV (no peers) that is one read of the title's
    record (none there) and three no-op DELETEs per download (video,
    audio, metadata);
  - `run_here` forgets the records of what its job makes, for any job (the
    title's kept as above);
  - `peer::download::adopt` records the pair's origin BEFORE
    `record_download` makes the row playable (a stems or lyrics ask in
    between would otherwise find no record); `fetched` records the same
    rows again once done.

  A download that runs here and then fails leaves a fetched pair in place
  without its record: the guard then hashes that audio, finds the peer's
  bytes, and the peer's stems and lyrics are still taken (correctly: it IS
  the peer's audio). Test fixtures of a peer's stems or lyrics record PP's
  audio as fetched from SNV (`TestNode::audio_from`), the state a real PP
  has after its download; the guard's own tests change PP's bytes so that
  one branch alone decides (the record, a stored hash, a hash taken now).
- Lyrics: never for an operator's ask here (`lyrics_manual_priority`,
  only while this node's paid AI is on, #264; a non-blank
  `lyrics_override_text`) on ANY row of the video (its rows serve
  one `{yt}_lyrics.json`; review round 5: the asked row only before), never
  for a video whose `{yt}_lyrics.json` here is a dub's subtitles (any row
  of it here dub-requested or `gemini-live-translate`), a failed read →
  here; one query, `lyrics::kept_local`, which the stand-in's look shares
  (V31's back-fill is a literal copy of it without the pipeline version: a
  stand-in it made for a video whose stale row awaits a reprocess is
  dropped by its first look). The dub and the Live-Translate track count
  on any row; an operator's mark only where the lyrics queue acts on it
  (review rounds 7-8): a text on a row of an ACTIVE playlist (the worker
  makes no other row's lyrics), a reprocess flag on such a row that is not
  parked (`queue_sql::LYRICS_NOT_PARKED`, bucket 1's own condition: the
  queue never takes another, so its flag is never cleared;
  `reprocess-all-stale` / `reprocess-catalog-with-new-gate` set it with no
  playlist filter, and the Reprocess route leaves `asr_gap` in place). The
  reprocess flag counts only while this node's paid AI is on (#264,
  ROZHODNUTÉ 6185176417: `kept_local` reads `paid_ai::enabled` once per
  call and binds it, 0/1, a bare `?` between the Live-Translate source and
  the version): with paid AI off the flag asks for a run this node cannot
  make (held every 30 min for good: PP rows 166, 225, 11 and 39 after an
  ops Reprocess), so the hook, the follow and the stand-in's look take the
  listed peer's copy under the same audio rule, and the take
  (`adopt_lyrics` → `mark_video_lyrics_complete`) clears the flag on every
  row. An operator's text, a dub and Live-Translate keep the lyrics local
  either way; SNV (paid AI on, no peer) is unchanged. A flagged row whose
  track here already carries the peer's source at its version
  (`NothingNewer`: source and version only, never the bytes) has nothing
  newer to fetch (#264 ROZHODNUTÉ, option a, finding 6188753933): with
  paid AI off `lyrics::nothing_newer` clears the flag on every row of the
  video (`answer_reprocess`, one UPDATE; a row affected = a flag was set),
  ends the wait and answers Done (INFO `exchange: an operator's reprocess
  is answered by the peer's copy served here`), recording no origin: the
  row leaves bucket 1, and another copy of the same source at the peer is
  the follow's (`changed` / `untracked`, which a recorded sha would hide).
  Without a flag, or with paid AI on, it runs
  here as before (`Exchange::local`: held while off). Re-fetching the same
  copy (option b) was rejected: it moves the same bytes and changes
  nothing. The
  peer's `/videos` row must match its catalog (pipeline version) and must
  not be `gemini-live-translate`; the same source at the same version as
  the row already serves = nothing newer → runs here (the daily full-mix
  upgrade stays local, even while the peer runs or queues that same
  upgrade: `NothingNewer` does not look at the peer's announcements, a known
  limit — once a day per full-mix song both nodes may try it). A track over
  16 MiB is refused before the transfer (`MAX_LYRICS_BYTES`: the part is
  read whole). A video whose track here stands in for a peer's copy takes
  no copy through the hook (review round 3: the hook adopted one row and
  left the video's other rows on the stand-in's columns for good): a Fetch
  there is handed to the stand-in (`Exchange::hand_to_standin`: the
  stand-in due now, the row put back for `recheck_after`, no attempt,
  counted as waiting against the 2 h bound, review round 4; after the bound
  the job runs here, still standing in, through `run_here_standing`: the
  spent bound is KEPT, so a run put back runs here again at once, review
  round 5; the look's `fetched` ends it, so does a stand-in kept for good);
  the stand-in's own look takes the
  copy into every row, whatever its source ("The lyrics wait for a peer
  that has the song" below). The JSON is parsed as a typed
  `LyricsTrack` whose
  `source` must equal the row's (a refused part is deleted), renamed into
  `{yt}_lyrics.json`; `adopt_lyrics` writes source, version and alignment
  model through the lyrics row's one writer (`mark_video_lyrics_complete`),
  then the ★ and the translation version (0 when this row asks another
  gender, so the retranslate pass redoes the SK lines; a row with no
  gender, auto, takes the peer's: the gender its SK lines are in). The
  worker then sends `LyricsCompleted`, as for its own lyrics. A refused
  track's error text is cut to `metadata::health::bounded_error`.
- Repair: `peer_title` at the top of `reprocess_one`, before the per-video
  backoff and the rate-limit cooldown (both are about the providers; a
  peer's title costs none). `process_all` no longer returns early in the
  cooldown, and a rate limit no longer stops the batch: the rest of it
  asks no provider but still takes the peers' titles. The peer's catalog
  must list the video's metadata at version ≥ 1 (a parser's title there
  costs no `/videos` request) and `/videos` must match that entry's sha256
  (`PeerMetadata::to_bytes`); `PeerTitle::of` (`adopted_title`) decides.
  #229 item A: with no peer's title yet the repair WAITS
  (`peer::repair::waits_for_peer`, `ReprocessOutcome::WaitsForPeer`: no
  provider, no backoff) while the listed peer this node took the song's
  audio from lists that same audio (sha256) or cannot be read, bounded at
  2 h (`peer_waits` job `metadata`, `decide::gives_up`); a peer's title
  taken ends the wait (`repair::end_wait`); past the bound, or for a song
  this node downloaded itself or whose peer holds another audio, the
  providers repair it. `apply_title` is the
  ONE repair write (#136 locked re-check + rename + record), from a peer's
  title or the providers'; the origin goes to `peer_fetches` (kind
  `metadata`, `download::record_title`) only once it wrote the title (a row that
  left the queue meanwhile keeps no trace).
- The kill switches (`lyrics_worker_enabled` / `stem_worker_enabled`) stop
  the whole tick, the fetch included. The download and repair workers have
  none; `dub_worker_enabled` stays off at PP until the owner wants dabing
  there.

## The lyrics wait for a peer that has the song (`peer::standin`, V31; PP audit 6054582866)

The live case (8.10.2026): PP fetched `8ohdO2nINEI` from SNV, its stems
waited for SNV (`PeerRunsIt`), and its lyrics logged `exchange: no peer has
it - processing here … why=NobodyHasIt`. SNV listed no lyrics job (its
lyrics waited on its stems), PP's AI calls failed (no AI proxy reachable
from PP), and the degraded track at the current pipeline version was never
replaced: a local result leaves the lyrics queue for good (served, or
parked `no_source` by `fail_song`, until #263 made an error a deferral).
Three rules:

- **SNV announces lyrics that wait on its own queued stems** ("Queued jobs"
  above).
- **A lyrics job waits while the peer it took the song from has it**
  (`decide`, above): that peer makes the lyrics from the very audio this
  node fetched, while a node's own track stays at its version for good (and
  PP's is degraded). Only THAT peer (review round 1): a node whose audio is
  its own download or a copy (no `peer_fetches` audio record) waits on
  nobody and processes its lyrics at once (a peer's lyrics would not fit
  its audio), and two nodes listing each other (phase 2) never wait on
  each other's audio. And only while it lists that very audio (review
  round 2, the record's sha256): a source that downloaded the song again
  lists another audio, whose lyrics the audio guard would refuse; one that
  announces the video's audio (re-hashing it, or downloading it anew) is
  waited for, bounded (review round 8: "nobody has it" then ran the job
  here with no stand-in). The stems do not wait on the song (the same model on every node: a local
  separation is not degraded), nor does the download (it fetches the song
  itself).
- **A track made here while a peer had the song STANDS IN for the peer's
  copy** (`peer_standins` `(youtube_id, job, peer, made_at_ms,
  next_check_ms)`, `models_peer::{record,due,recheck,forget}_standin`,
  its peer read by `models_peer::standin_peer` / `Exchange::standin_peer`):
  - recorded (`Exchange::stand_in`, INFO `exchange: made here while a peer
    has the song - its copy replaces this one once it has it`, first looked
    at 10 min later) when the lyrics job runs here after asking while the
    peer it took the song's audio from had it: `ask` →
    `Local(WaitedLongEnough)` for the listed peer `song_from` names, its
    catalog read now or not (`decide::song_source`; review round 2: an
    outage at the bound kept the degraded track for good), or
    `after_failed_fetch` giving up on that peer's copy (a peer the audio
    did not come from: no stand-in);
  - kept AS IT WAS while the job runs here again (`ask` → any `Local`,
    the hand-off or `after_failed_fetch` giving up on any peer, while it
    stands in: `Exchange::run_here_standing` never touches the record, its
    age and next look stay, a DEBUG line; review rounds 3 and 7: an INFO
    and a reset recheck curve per putting back before, then a drop and a
    write-back). Such an ask does not
    read `song_from` and is decided with its bound spent (`waited` =
    `MAX_PEER_WAIT`: it waited once), so a local run put back after the
    bound (for its stems, memory, the wall) or a later reprocess waits for
    no peer again — neither on the song (review round 2) nor on a peer's
    announced job (review round 4: SNV lists the lyrics as queued while its
    stems are, so that was a new 2 h per putting back); a peer holding the
    copy still comes first, handed to the look below;
  - over (`Exchange::drop_standin`) in `run_here` (an operator's ask,
    another audio: the job's own result is final) and `fetched` (the
    peer's copy is in place, through the look below; the hook never adopts
    for a stand-in, it hands the copy to the look). The stand-in path calls
    `run_here` first, then records;
  - V31 back-filled it once: a video whose audio a peer gave (a
    `peer_fetches` audio record) with a lyrics result made here (a
    `lyrics_source`, no lyrics record), no dub / Live-Translate on any row
    and no operator's mark the lyrics queue acts on (`kept_local`'s rule as
    a literal copy, without the pipeline version), due at once (PP's
    `8ohdO2nINEI`; SNV fetches
    nothing). Known limit: an operator's reprocess made at PP before V31
    has the same shape (the manual flag is cleared at completion) and is
    superseded once;
  - the lyrics worker's tick, right after its kill switch
    (`supersede_next`, then `LyricsCompleted` for each row it adopted):
    ONE due stand-in (the one due longest), RESCHEDULED FIRST to a quarter
    of its age, 10 min to 6 h (`standin_recheck`: a peer that never makes
    the lyrics costs four catalog lookups a day). Then:
    - every row of the video read; none left → dropped. The audio check
      reads a row that records an audio (rows share it), else the lowest
      (review round 1: a lowest row with none kept the stand-in waiting
      forever);
    - an operator's text or ask (an ask only while paid AI is on, #264),
      a dub or a Live-Translate row on the video (`lyrics::kept_local`, the
      hook's own query) → dropped, no peer asked (a dropped stand-in also
      ends a spent wait its hand-off kept);
    - the listed peers' catalogs (cached 60 s): the first holding the
      lyrics at this node's version (`holds`) → the audio guard's verdict
      (`Exchange::audio_verdict`, the half of `unless_peers_audio` that
      acts on nothing; its only side effect is the on-demand hash it
      stores): another audio → dropped; this node's pause, or
      it cannot tell yet → asked again at the recheck;
    - `lyrics::peer_row` (the size bound, the peer's row against its
      catalog, never the Live-Translate track) and `lyrics::place` (the
      fetch, the typed parse, the source check, the rename into
      `{yt}_lyrics.json`): a failure WARNs (`exchange: a peer's copy of a
      stand-in was not taken - asking again later`) and waits for the
      recheck;
    - every row of the video takes the peer's lyrics columns
      (`adopt_lyrics`: the file is the video's), then `fetched` (the
      origin recorded, the wait ended, the stand-in dropped, INFO
      `exchange: done with a peer's copy`) — only once EVERY row took it
      (review round 2): a row whose write failed (WARNed) keeps the
      stand-in, rescheduled, and its next look places the copy into every
      row again;
    - settings that do not hold WARN (`exchange: a stand-in waits - the
      settings do not hold`) and wait for the recheck.

  The peer's copy replaces the stand-in whatever its source: unlike the
  hook's `NothingNewer`, no same-source check (two runs of the same tier
  are not the same track). INFO `exchange: a stand-in is kept for good -
  the peer's copy is not taken` (`why`) for a dropped one; DEBUG `exchange:
  a stand-in waits - …` for one asked again at its recheck. Known limit
  (the hooks' too): an operator's Reprocess clicked during the transfer is
  cleared by the adoption (`mark_video_lyrics_complete` sets the manual
  flag to 0); the window is the transfer, a few seconds. The supersede and
  a local lyrics run never overlap: both run inside the lyrics worker's one
  tick (the supersede first).
  OPEN for phase 2 (SNV listing PP): a stand-in at SNV whose song came from
  PP would take PP's copy whatever its tier, and PP's track is the degraded
  one (no AI proxy at PP); which node's lyrics may replace which is to be
  decided with the phase-2 tie-break ("Kinds, versions, jobs"). Also OPEN
  there (review round 7): the look takes the first listed peer that holds
  the lyrics (`peers_lyrics`), not the stand-in's recorded peer first, so
  another peer's copy of another audio drops the stand-in for good even
  when the source's copy would fit (one peer in phase 1: no effect).
- **The same gap elsewhere, checked (design record 6056986290):** a
  copy taken once was never asked for again: #264 closed that ("The
  lyrics follow the peer's copy" below). The
  metadata repair has none (a failed provider call keeps the row in the
  repair queue, and `peer_title` is asked first on every pass; a provider
  title made here has the peer's rank, 1); the translation is part of the
  lyrics track (adopted and superseded with it; `retry_missing_translations`
  / the retranslate pass rewrite only this node's own track); the dub is
  not exchanged (`dub_worker_enabled` off at PP, a dubbed video's lyrics
  local by design).
- Tests: `queued_tests.rs::lyrics_waiting_on_their_queued_stems_are_queued`,
  `decide_tests.rs::{a_lyrics_job_waits_while_a_peer_has_the_song,
  a_lyrics_job_waits_only_on_the_peer_it_took_the_song_from,
  a_lyrics_job_waits_only_for_the_audio_it_took,
  a_lyrics_job_waits_while_its_source_announces_the_songs_audio}`,
  `kind_tests.rs::only_the_lyrics_wait_while_a_peer_has_the_song`,
  `lyrics_tests.rs::{lyrics_wait_while_a_peer_has_the_song,
  lyrics_of_a_song_downloaded_here_do_not_wait_for_a_peer,
  a_stand_in_met_by_the_hook_is_replaced_in_every_row,
  a_stand_in_handed_the_copy_runs_here_after_the_bound,
  a_stand_ins_spent_bound_survives_a_pick_with_the_peer_unreachable,
  a_reprocess_left_on_an_inactive_playlists_row_does_not_keep_the_lyrics_here,
  an_operators_ask_on_another_row_of_the_video_keeps_the_lyrics_here,
  an_operators_mark_the_queue_never_acts_on_does_not_keep_the_lyrics_here,
  the_kept_local_sql_binds_four_bare_parameters_in_text_order}`,
  `held_tests.rs::{a_reprocess_flag_keeps_the_lyrics_here_only_while_paid_ai_is_on,
  an_operators_text_or_a_dub_keeps_the_lyrics_here_while_paid_ai_is_off,
  an_operators_reprocess_takes_the_peers_copy_while_paid_ai_is_off,
  a_reprocess_of_the_peers_copy_served_here_is_answered_while_paid_ai_is_off,
  with_paid_ai_on_the_peers_copy_served_here_runs_here_and_keeps_a_flag,
  a_reprocess_flag_with_an_operators_text_or_a_dub_is_left_alone_while_paid_ai_is_off}`
  (#264),
  `standin_tests.rs` (the supersede over two real nodes: every row, a
  parked track, the check row with an audio, the recheck, another audio,
  an operator or a dub, no row, the order, the recheck curve, every row or
  none over, an inactive playlist's reprocess flag no owner, nor a
  reprocess flag while paid AI is off (#264); the stand-in
  recorded after the bound — its source read or
  unreachable — and after a failing fetch from that source only, kept as
  it was when the run is put back (no new wait on the song or on an
  announced job) or another peer's fetch fails, ended by `run_here` /
  `fetched`, a spent wait ended with a stand-in kept for good),
  `db/mod_tests_v31.rs` (the back-fill's cases),
  `lyrics/worker_tests_peer.rs::the_worker_replaces_a_stand_in_with_the_peers_copy`.

## The lyrics follow the peer's copy (`peer::follow`, #264)

The owner at PP, 13.10.2026: "ak sa v snv nejaky preklad vylepsi prerobi tak
by si pp mal zobrat novsiu verziu aby sa nestavalo ze v snv budeme pracne
zlepsovat prepisy a preklady no nic z toho sa do pp nedostane!" Design
record: #264 comment 6146849106.

- **The gap:** the lyrics hook asks a peer only for a row the lyrics queue
  picks. An adopted copy leaves buckets 1–3 for good (served at the current
  version), bucket 4's hook path says `NothingNewer` for the same source and
  version, PP's phase-0 copies carry no `peer_fetches` lyrics record, and a
  parked row (`asr_gap`, `unsupported_source`, `failed`, `empty`, a
  `no_source` V41 did not re-queue) is in no bucket (#263 point 3). So a
  reprocess, a register fix (#250), a retranslation or a ★ at SNV never
  reached PP.
- **Where:** `follow_next`, in the lyrics worker's tick right after the
  stand-in's look (`supersede_next`), then `LyricsCompleted` for each row it
  adopted. One tick: never beside the hook or a local run. It inherits
  `lyrics_worker_enabled` and the #230 hold (checked before it) and asks
  `Exchange::transfers_paused` itself (the operator's pause or the hold:
  nothing read, looked at again on the next tick). A node that asks no peer
  (SNV) reads nothing (`NodeConfig::asking`); settings that do not hold
  WARN once per look.
- **Cadence:** ONE song per look (the bound). A look reads the listed
  peers' catalogs through the 60 s cache; while it finds work the next look
  is the next tick, else `FOLLOW_IDLE` (15 min) later.
- **Candidates** (pure, `follow::candidates` / `follow::wants`): every
  video this node's lyrics worker serves (`queue_sql::LYRICS_ELIGIBLE`),
  with no row in the lyrics queue (`queued_later_where` through
  `queued::lyrics_rows`: the hook's), no stand-in (the stand-in's look's),
  and the first listed peer holding its lyrics at this node's version
  (`decide::holds`) listing a copy this node does not hold, in this order
  (`FollowWhy`), then by YouTube id:
  - `no_lyrics`: no row of the video serves lyrics here;
  - `changed`: the `peer_fetches` lyrics record names another peer or
    sha256. The RECORD decides, never a hash of the file here: a copy this
    node retranslates for another gender would otherwise be fetched again
    on every look;
  - `untracked`: a track no record names (a phase-0 copy, an old attempt
    here), only while this node's paid AI is off (`may_run_here(Lyrics)`
    false: it makes no lyrics itself). With paid AI on such a track is the
    node's own (an operator's reprocess result, bucket 4's ★ retry) and is
    never undone by a peer's copy.
- **The take** (`follow::follow`): `lyrics::kept_local` (an operator's text
  or ask the queue acts on — an ask only while paid AI is on, #264 —, a
  dub, Live-Translate) → passed over
  `FOLLOW_KEPT` (6 h); the audio guard (`Exchange::audio_verdict`, the row
  `lyrics::audio_row` picks) → another audio passed over `FOLLOW_KEPT`, "not
  now" `FOLLOW_RETRY` (30 min); then `lyrics::take_into_rows` (shared with
  the stand-in's look: `peer_row` + `place` + `adopt_lyrics` into EVERY row
  of the video). The old `{yt}_lyrics.json` is served until the verified
  part is renamed over it, and stays when anything before the rename
  fails (the peer's row, the fetch, the parse, the source check). Only
  once every row took it does `Exchange::took` record the origin (the new
  sha), end a lyrics wait and drop a stand-in; a row that refused its
  columns AFTER the rename leaves no record and serves the new file under
  its old columns (source, ★, translation version) until the next look
  after `FOLLOW_RETRY` takes it again (the stand-in's look behaves the
  same). A failed take WARNs (`exchange: a peer's newer lyrics were not
  taken - asking again later`) and waits `FOLLOW_RETRY`; so does a song
  just taken (review round 1: `took` only WARNs a failed record, and the
  copy would otherwise be fetched again on every tick).
- **Passed over** songs are kept in memory against the peer's sha256: a
  new copy at the peer is looked at at once; a restart forgets them.
- **No paid AI:** it only fetches. `adopt_lyrics` gives a row that asks
  another translation gender version 0, as the hook does; its retranslation
  is held while paid AI is off, and the record keeps the follow from
  fetching the copy again.
- **Visible:** one INFO per followed song, `exchange: followed the peer's
  lyrics` (`youtube_id`, `peer`, `why`, `rows`, the sha's first 12
  digits); `GET /api/v1/exchange/status` → `follow: {followed, last:
  {youtube_id, peer, why, at}, last_look, wanted, passed_over, last_error:
  {youtube_id, peer, error, at}}` since this process started.
- **Not followed:** the stems (they change only with `STEMS_VERSION`,
  which re-queues them here and the hook takes the peer's); a ★ toggled at
  SNV without a new track (the admin toggle; „Nesedí" queues a reprocess,
  whose new track is followed): it reaches PP with the next track. The
  titles follow in their own step (#269, next section).
- Known limit (the hooks' and the stand-in's too): an operator's Reprocess
  clicked at this node during a take is cleared by the adoption
  (`mark_video_lyrics_complete` sets the manual flag to 0); the window is
  the transfer. Each look also scans the peer's catalog once per video
  (`decide::holds`): ~6 000 entries × the catalog's videos, milliseconds
  per tick while a node catches up, every 15 min after.
- OPEN for phase 2 (SNV listing PP): SNV would follow PP's copies of the
  same audio too; which node's lyrics may replace which is the phase-2
  tie-break ("Kinds, versions, jobs").
- Tests: `peer/follow_tests.rs` (two real nodes: a changed copy into every
  row with the record and the status through the router, the copy taken
  not fetched again, another audio never, the operator's pause and the
  hold, parked rows filled, a failed take keeps the old track, a row that
  refused leaves no record, a record that failed is not fetched every
  tick, one song per look and the idle wait, untracked
  only with paid AI off, a node with no peer, the queue and a stand-in left
  alone, an operator's lyrics or a dub kept, a reprocess flag kept only
  while paid AI is on (#264); the pure `wants`,
  `candidates`, `FollowState`), `lyrics/worker_tests_peer.rs::
  {the_worker_follows_the_peers_newer_lyrics,
  the_worker_fills_a_parked_row_from_the_peer}`.

## The titles follow the peer's (`peer::follow_title`, #269)

The same owner's rule, for titles: an operator's correction at SNV
(`PATCH /api/v1/videos/{id}`, `'manual'`, every row, files renamed) never
reached a song PP already held, because PP asks a peer for a title only at
its download and in its metadata repair (rows of `REPAIR_QUEUE_WHERE`).
Design record: #269 comment 6190388058.

- **Where and how often:** `follow_title::follow_next`, in the lyrics
  worker's tick right after the lyrics follow, so it inherits
  `lyrics_worker_enabled` and the #230 hold (checked before it): switching
  the lyrics worker off at PP stops the title follow too. The lyrics
  follow's own machinery (`follow::FollowState<TitleWhy>`, its own copy
  `Exchange::title_follow`, generic over the "why"; the shared first step
  `follow::look_config` and `follow::peer_reads`): ONE video per look, the
  next tick while a look finds one, else `FOLLOW_IDLE` (15 min);
  `transfers_paused` (the operator's pause, #230's hold) reads nothing; a
  node that asks no peer (SNV) reads nothing. No paid AI: it only reads the
  peer's catalog and its `/videos` row.
- **Candidates** (`follow_title::held_titles` + the pure `candidates` /
  `wants`): every video this node holds downloaded (a row with
  `normalized = 1` that `queue_row!()` takes) with NO row in the metadata
  repair queue (those are the repair's, which takes a peer's title first),
  its title as this node's own catalog lists it (`catalog::metadata_for`:
  the version and the sha256 of `PeerMetadata::to_bytes`) and its
  `peer_fetches` metadata record; per video the first listed peer whose
  catalog lists its title at a version this node takes (≥ 1, a parser's
  never). `wants`, in order:
  - `same` (ROZHODNUTÉ on #269, the last comment there): this node's title
    is byte for byte the one the peer lists (the same sha256, so the same
    rank) and is not yet recorded as that peer's copy (no record, another
    peer's, a record of an older title): the look records the origin
    (`peer_fetches` kind `metadata`, that peer, that sha) and takes nothing
    — no `/videos` read, no rename, no row written. A phase-0 copy of
    SNV's operator title then follows SNV's later corrections. Trade-off,
    accepted: an identical correction made independently here follows SNV
    from then on (PP takes its titles and lyrics from SNV only, and an
    identical title is no loss);
  - never over a correction made here: a `'manual'` title that is not the
    copy recorded from that peer (no record, another peer's, or a record
    whose sha256 is not this node's title's own: an operator here corrected
    it after a take) stays;
  - `higher`: the peer's rank is above this node's (`metadata_version`:
    operator 2, provider 1, parser 0);
  - `changed`: this node's title IS the copy recorded from that peer (the
    record names it and its sha256 is this node's own title's) and the peer
    lists another sha256 (corrected or improved there, a revert included).

  An equal rank that is not the peer's recorded copy stays (a provider
  title made here).
- **The take:** the peer's `/videos` row (`PeerTitle::of`, its sha256
  against the catalog entry; a mismatch is a failed take, asked again
  `FOLLOW_RETRY` later or at once when a fresh catalog lists another
  title); then under `cache::SONG_FILES` the look's answer is checked
  again (`held_titles` of the one video + `wants`: a correction made here
  meanwhile, or a row now in the repair queue → nothing touched, passed
  over `FOLLOW_RETRY`); every row's files are renamed FIRST
  (`metadata::manual::rename_rows`, named after the peer's title), and
  only when every set moved is the title written on every row
  (`metadata::manual::spread_title` with the peer's label: a peer's
  operator title stays `'manual'` here and keeps its rank; `gemini_failed
  = 0`) and the origin recorded (`download::record_title`, its one INFO
  `exchange: a peer's title was taken`). A file that cannot move (the
  player holds it on Windows) leaves every title as it was, the files
  recorded where they are: the next look after `FOLLOW_RETRY` tries again.
  Written the other way round, the next look would read the title as the
  copy already taken (or, for a `'manual'` title with no record, as this
  node's own correction) and never rename the files again. A `same` is
  only recorded (`record_same`), also under the lock after the same
  re-check (a title changed here meanwhile → nothing recorded, passed
  over `FOLLOW_RETRY`).
- **A download run here keeps the title's record** (ROZHODNUTÉ on #269):
  `Exchange::forget_origins` drops the records of everything the job
  makes (`ask::forgotten`), but the metadata one while this node's title
  is still the recorded copy (`follow_title::title_is_recorded_copy`: the
  record's sha256 = this node's own title's; a failed read WARNs and
  drops it, as before). A local re-download (the 48 kHz reset, a fetch
  given up) keeps a `'manual'` title (`download_title`), so the peer's
  later corrections still follow; a title already changed here loses it.
  The download then writes its own title: one that changes it leaves a
  record whose sha256 no longer matches, which `is_copy_of` reads as no
  copy (inert) until the title is the peer's bytes again.
- **`apply_to_video` is the same two steps** (`spread_title` with
  `'manual'`, then `rename_rows` after each row's own title): one rename
  and record path for an operator's correction and a peer's title.
- **Visible:** the DEBUG `exchange: followed the peer's title` (`why`,
  `rows`); a `same` logs one INFO `exchange: this node's title is the
  peer's - its origin recorded`; a failed take WARNs (`exchange: a peer's
  newer title was not taken - asking again later`); `GET
  /api/v1/exchange/status` → `title_follow`, the shape of `follow` with
  `why` `higher` | `changed` | `same` (a `same` counts in `followed`). PP's
  phase-0 titles that equal SNV's are recorded one per lyrics tick after
  the release (`why: same`).
- **Known limits:** a peer's `'manual'` row with `gemini_failed = 1` (none
  is written since #136's PATCH) is taken with `gemini_failed = 0`, so this
  node's own bytes differ from the peer's and the title then reads as a
  correction made here: not followed again. A failed `record_title`
  (WARNed) leaves the title with no record; the next look then finds it
  byte for byte the peer's and records it (`same`).
- OPEN for phase 2 (SNV listing PP): which node's titles may replace which
  is the phase-2 tie-break ("Kinds, versions, jobs").
- Tests: `peer/follow_title_tests.rs` (two real nodes: an operator's
  correction at SNV into every row with the files, the record and the
  status through the router; the next correction and a revert follow; a
  correction made here stays, also over an older record; an equal rank
  stays, a higher one is taken with the peer's label; a busy file retried;
  the pause and the hold; a node with no peer; one video per look and the
  idle wait; the repair queue left to the repair; a correction made during
  the take; the take waiting for the song-files lock; a row that no longer
  matches the catalog; `held_titles`' rows; a byte-identical title recorded
  then followed, not recorded when changed meanwhile; a download run here
  keeping the record of the title it keeps, forgetting it for a changed
  title; the pure `wants` (an operator's title here stays even under a rank
  above 2; `same` for every unrecorded identical title above a parser's),
  `candidates` and `FollowState<TitleWhy>`),
  `ask_tests.rs::a_run_here_keeps_only_the_record_of_a_title_still_the_peers`
  (`forgotten`), `wire_tests.rs::a_titles_sha256_is_the_one_of_its_bytes`,
  `lyrics/worker_tests_peer.rs::the_worker_follows_the_peers_corrected_title`.

## PP's workers on (MAIN SESSION OPS, after the release with lanes 7–9 reaches PP)

1. Check PP runs it (`/api/v1/status` version) and its exchange holds:
   `GET /api/v1/exchange/status` → `node_name: pp`, `config_error: null`,
   peer `snv` with `has_key` + `cf_access`; `POST /api/v1/exchange/probe`
   → `ok`.
2. PATCH PP `{"lyrics_worker_enabled":"true","stem_worker_enabled":"true"}`
   (phase 0 had them `false`); leave `dub_worker_enabled` as it is.
3. Watch PP's log for `exchange:` lines and the status's `peers[0].last_read`
   / `jobs`; `SELECT * FROM peer_fetches` / `peer_waits` on PP's DB copy.
4. Live check: a new video in a playlist both sites sync; once SNV has
   processed it, PP logs `exchange: done with a peer's copy` for its
   download, stems and lyrics, and no `stem worker: separating` for it.
5. The PP lyrics lane (after the release that carries it reaches PP): while
   SNV runs the new song's stems and lyrics, PP's lyrics log `exchange: a
   peer will have it, or could not be asked - waiting` with `job=lyrics`
   and `why=PeerRunsIt` (SNV announces lyrics waiting on its stems) or
   `why=PeerHasTheSong`, and NEVER the DEBUG `exchange: no peer has it -
   processing here … job=lyrics why=NobodyHasIt` for a song PP fetched
   from SNV while SNV still lists the very audio PP took (a song SNV
   downloaded again logs it by design; a run put back while it stands in
   logs the DEBUG `exchange: run here again - it still stands in for the
   peer's copy`). Then `exchange: done with a peer's copy` with
   `job=lyrics source=peer:snv`. The stand-in V31 back-filled for
   `8ohdO2nINEI` is replaced within PP's first lyrics ticks after the start
   (the look takes ONE due stand-in per tick; the back-filled ones, all due
   at 0, in YouTube-id order) (`exchange: done with a peer's copy`,
   `job=lyrics`, for that id;
   `SELECT * FROM peer_standins` empty after it) once SNV lists that
   video's lyrics at PP's pipeline version and PP's audio check says it is
   SNV's audio; until then the DEBUG `exchange: a stand-in waits - …` names
   why, and it is looked at again 10 min to 6 h later.
6. The lyrics follow (#264, after the release that carries it reaches
   PP): `GET /api/v1/exchange/status` → `follow.last_look` set within
   15 min of the start, `follow.wanted` falling one song per lyrics
   tick while PP catches up (its phase-0 copies are `untracked` while
   paid AI is off), `follow.last_error` null or naming a song; PP's log
   `exchange: followed the peer's lyrics` per song. Then a song SNV
   re-runs reaches PP within ~15 min of SNV's hash pass.
7. An operator's Reprocess at PP (#264, after the release that carries
   the paid-AI rule of `kept_local` reaches PP): rows 166, 225, 11 and 39
   read `has_lyrics = 1` with SNV's source at v22 and
   `lyrics_manual_priority = 0`; PP's log shows `exchange: done with a
   peer's copy` (`job=lyrics`) or `exchange: followed the peer's lyrics`
   once per video, and no more `paid AI is off - still held` for them.
   A Reprocess at PP of a song that already serves SNV's copy logs
   `exchange: an operator's reprocess is answered by the peer's copy
   served here` once and its rows read `lyrics_manual_priority = 0`.
8. The title follow (#269, after the release that carries it reaches
   PP): correct a test title at SNV (an operator PATCH of a song no event
   uses); within one look (≤ 15 min) PP's rows read it with
   `metadata_source = 'manual'`, PP's log shows `exchange: a peer's title
   was taken` for it, `title_follow.last` names it (`why: higher`). Revert
   it at SNV: PP follows back (`why: changed`). Before that, right after
   the release, PP's titles equal to SNV's are recorded one per lyrics
   tick (`why: same`, INFO `exchange: this node's title is the peer's - its
   origin recorded`), `title_follow.wanted` falling to 0.

## Tests

- `peer::rig::TestNode` = a node with its own in-memory DB, cache dir and a
  real 127.0.0.1 port serving `peer::router`; `give_song` / `give_stems` /
  `give_lyrics` / `hash_now`; `SNV_KEY` / `OTHER_KEY` (fixtures contain
  `example`, never a real key); `counting_chain` = a one-provider metadata
  chain that counts its calls. Two nodes talk over real HTTP
  (`client_tests.rs`, `fetch_tests.rs`, `lan_tests.rs`, `ask_tests.rs`,
  `download_tests.rs`, `stems_tests.rs`, `lyrics_tests.rs`,
  `repair_tests.rs`, `audio_tests.rs`, `transfer_probe_tests.rs`,
  `held_tests.rs` (item C: paid AI off), and the workers'
  `*_tests_peer.rs`). To prove a write happens BEFORE a later
  step, make that step fail: a test trigger `CREATE TRIGGER … BEFORE
  UPDATE ON videos BEGIN SELECT RAISE(ABORT, '…'); END` fails
  `record_download`, and the origin must already be recorded
  (`download_tests::an_adopted_pair_records_its_origin_before_the_row_plays`).
  A guard with two branches needs a test where ONE branch alone decides
  (change PP's bytes so the hash says no while the record says yes, and
  the reverse); a fixture where both agree tests neither.
  `TestNode::audio_from(yt, peer)` records
  this node's audio as fetched from `peer` at the sha every node's
  `give_song` audio has (`rig::song_audio_sha`).
- To bring an operator's mark to the follow (`follow::follow`'s
  `kept_local`), put it on a second row that is outside the lyrics queue
  NOW but that the queue WILL take: one not downloaded yet
  (`normalized = 0`). A row in the queue never reaches the follow (it is
  the hook's), and a `removed_at` / test-item row is one the queue never
  takes: `kept_local`'s operator clauses do not apply `queue_row!()`, so
  such a fixture pins that gap instead of a real ask (#264 review round
  1). `TestNode::manual_flags(yt)` reads every row's reprocess flag.
- wiremock stands in for Cloudflare Access and a peer (`client_tests.rs`,
  `fetch_tests.rs`); the routes go through the real `peer::router`
  (`api_tests.rs`, `lan_tests.rs`). A real-time rate test asserts a LOWER
  bound only (a slow runner passes); exact rates run on a paused clock
  (`throttle_tests.rs`).

## Writing a lane's docs (lane 2: review rounds 7–9 on this alone)

- Code that only later lanes call: every doc comment and rules line about
  what a LATER lane builds says it as future work and names the lane that
  does it ("lane 3's catalog is to list them"), never in the present tense.
- Read the lane from the plan's lane sections, not from memory: the lane
  that first CALLS the code is often not the one that builds the API it
  goes through (`Exchange::ask` is lane 7's, but "nothing calls `ask` yet";
  the first production caller is lane 8's download hook).
- A design point a later lane owns (e.g. lane 7's tie-break) is written as
  OPEN with its constraints, never as a rule this lane picked.
- Do this pass before the first review round: each later round reads the
  same docs again.
