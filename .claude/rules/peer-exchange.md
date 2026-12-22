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

The full text of this rule is in `.claude/rules-reference/peer-exchange.md`, which is not loaded automatically: before you change this area, grep that file for the topic, or take the line number from the index, and read that section there.

## Index of the full text (line number: section)

- 23: Settings (`peer::config::NodeConfig`, read live — no restart)
- 66: `GET /api/v1/exchange/status` (`peer::lan`, LAN API, no peer key)
  - 68: Answers `{node_name, serving, transfers_paused (the operator's own pause), background_hold (#230), config_error, peers: [{name, base_url…
  - 82: A config that does not hold reads as the exchange OFF (no node, not serving, no peer) plus `config_error` = the reason.
  - 84: `POST /api/v1/exchange/probe` (LAN, no key) reads every peer's catalog now, one after the other: `[{name, base_url, ok, artifacts, jobs…
  - 89: `POST /api/v1/exchange/probe/transfer` (LAN, no key; `peer::transfer_probe`, the #229 follow-up lane) transfers one real artifact of every…
  - 120: Later lanes may ADD fields to `ExchangeStatus` / `PeerStatus`.
- 122: Wiring
- 150: Kinds, versions, jobs (`peer::kind`, `peer::wire`, `peer::board`)
  - 152: Kinds (`kind::ArtifactKind`, serde snake_case): `video`, `audio`, `stem_vocals`, `stem_instrumental`, `lyrics`, `metadata`; `parse` reads a…
  - 156: `Catalog::sanitized` keeps only what this node can use (Review Focus 3): - an entry needs a known kind and a valid YouTube id; an artifact…
  - 171: A node takes a peer's artifact only at ITS OWN current format (`kind::acceptable`): `MEDIA_VERSION` (video/audio), `STEMS_VERSION`…
  - 176: The metadata version says who named the title (`kind::metadata_version`): `manual` = 2 (an operator); the chain's provider label `gemini`…
  - 190: Jobs (`kind::Job`): Download (needs video+audio, makes video+audio+metadata), Lyrics, Stems (needs and makes both stems).
  - 192: A catalog's job entry is `wire::CatalogJob { youtube_id, kind, node, state, started_at }`, one per kind the job makes.
  - 201: A RUNNING job is announced by the in-memory `board::JobBoard` while its `#[must_use]` `JobGuard` lives (`Exchange::announce(youtube_id…
  - 211: QUEUED entries are not on the board: the catalog adds them from the rows (`peer::queued`, below).
  - 215: The tie-break for queued jobs (design record 6035823568): a node waits only for a peer listed in its OWN `peers` (`Exchange::ask` reads…
  - 224: `wire::PeerMetadata::to_bytes` = the metadata artifact's canonical bytes (serde field order; the catalog's metadata sha256 is over them…
  - 229: Tests: `peer/kind_tests.rs`, `peer/wire_tests.rs` (a newer peer's catalog: Review Focus 3), `peer/board_tests.rs`.
- 234: The catalog and its sha256 cache (`peer::catalog`, `peer::hasher`, V29)
- 276: Queued jobs (`peer::queued`; ROZHODNUTÉ 6022851957 point 2)
- 316: The peer API (`peer::api`)
  - 318: `GET /api/v1/peer/catalog[?since=<RFC 3339>]`, `GET /api/v1/peer/videos/{id}`, `GET /api/v1/peer/artifact/{id}/{kind}`, and (#355) `PUT…
  - 331: The guard (a `route_layer`, in this order): 404 when this node does not serve (no name, no key, or settings that do not hold, WARNed); 401…
  - 341: `videos/{id}` = `wire::PeerVideo {metadata, duration_ms, lyrics: PeerLyrics {source, pipeline_version, alignment_model, reference…
  - 348: `artifact/{id}/{kind}`: 404 for an unknown or absent kind (a dubbed video's lyrics too), 400 a bad id; files through tower-http `ServeFile`…
  - 356: SNV's post-deploy gate `e2e/post-deploy-peer-serving.spec.ts` needs no key: the status says node `snv`, settings that hold, serving…
- 364: The peer client (`peer::client`, `peer::fetch`)
- 407: PP deploy (`deploy-pp.yml`)
  - 409: PP gets main releases only: `workflow_run` of CI on `main` (green, push, and still main's tip) or an explicit `gh workflow run…
  - 416: resolume-snv away (#325, the owner 29.11.2026: "a pp ti na teraz nestaci"): its runner is off, so a dev run's SNV deploy stays queued and…
  - 441: GitHub fires `workflow_run` `completed` for EVERY attempt of a run.
  - 456: Its own concurrency group `deploy-pp` (an offline PP runner never blocks CI), never cancelled half-way.
  - 466: Runner: label `resolume-pp` ONLY (`RUNNER_LABELS=self-hosted,windows, resolume-pp` for `scripts/setup-runner.ps1`, which refuses `resolume`…
  - 471: The deploy downloads the run's `tauri-installer` + `dist` and checks them (one installer, an `index.html`), the box (`COMPUTERNAME` must be…
  - 493: "Start SongPlayer" is `if: always()` (the one step that may be): after a failed install or profile step, or a cancel, it starts the task…
  - 511: PP is often off. A job queued on an offline self-hosted runner fails after 24 h; `ci.yml` keeps `dist` 5 days (as `tauri-installer`), so…
  - 517: Post-deploy at PP: `post-deploy-pp.config.ts` = `post-deploy-pp.spec.ts` + `post-deploy-max.spec.ts` (needs Node.js at PP).
  - 598: "produkcia beží" at PP: - `gh workflow disable deploy-pp.yml` first: no new run starts; also cancel any deploy-pp run already pending or…
  - 617: Security: PP and SNV are self-hosted runners of a PUBLIC repository.
  - 624: A DB copied SNV → PP carries SNV's `node_name` / `peer_api_key`: PATCH PP's `node_name=pp` and `peer_api_key=""` before that DB's first…
  - 626: Guards: `scripts/tests/test_deploy_pp_workflow.py` (the triggers, the main-tip rule, the label both ways (every other `runs-on` a one-line…
- 634: Ask first (`peer::decide`, `peer::ask`, V30)
  - 636: `decide` (pure), the first case that applies: a peer holding EVERY needed artifact (`Job::needs`) at a version this node takes → Fetch…
  - 654: `Exchange::ask(job, youtube_id)`: settings that do not hold → Local (WARN); not asking (no node name or no peer: SNV in phase 1) → Local…
  - 660: Every job that runs here after a peer read goes through `Exchange::run_here`: it ENDS the job's wait (`Exchange::end_wait`), forgets the…
  - 680: A fetch refused by this node's own pause logs at DEBUG (it recurs for every row on every tick while the pause lasts); other fetch failures…
  - 682: Rechecks back off (`recheck_after`): a quarter of the wait so far, 2–20 min, never past the bound, at least 1 min.
  - 694: A wait on a peer's announced job ignores versions: after a dev-only bump of `LYRICS_PIPELINE_VERSION` / `STEMS_VERSION` / `MEDIA_VERSION`…
  - 700: A wait whose row was dropped meanwhile (a song removed from a playlist) stays in `peer_waits` until the daily `peer::leftovers` pass (#261…
  - 714: `Exchange::fetched` ends the wait and records each artifact's origin in `peer_fetches` (node, version, sha256; `source = peer:<node>` in…
  - 720: #229 item C (`paid-ai.md`): while this node's paid AI is off, a job that calls it (`Job::paid_ai`: the lyrics) never runs here.
  - 730: Each hook returns `PeerStep`: `Done` (the artifacts are in place and recorded), `Deferred` (the row's own recheck column moved, NO attempt…
- 739: The download job (`peer::download`, the `DownloadWorker` hook)
- 791: Stems, lyrics, metadata repair (`peer::{stems, lyrics, repair}`)
  - 793: Stems: the hook runs after the kill switch, the dub and wall defers, the pick and the terminal skip, and BEFORE the venv's `return` (the…
  - 806: The audio guard (`peer::audio`, the #229 follow-up lane): a peer's stems and lyrics (★ or base tier: every track's line timings were…
  - 906: Lyrics: never for an operator's ask here (`lyrics_manual_priority`, only while this node's paid AI is on, #264; a non-blank…
  - 974: Repair: `peer_title` at the top of `reprocess_one`, before the per-video backoff and the rate-limit cooldown (both are about the providers…
  - 994: The kill switches (`lyrics_worker_enabled` / `stem_worker_enabled`) stop the whole tick, the fetch included.
- 999: The lyrics wait for a peer that has the song (`peer::standin`, V31; PP audit 6054582866)
  - 1010: SNV announces lyrics that wait on its own queued stems
  - 1012: A lyrics job waits while the peer it took the song from has it
  - 1027: A track made here while a peer had the song STANDS IN for the peer's copy
  - 1120: The same gap elsewhere, checked (design record 6056986290):
  - 1130: Tests: `queued_tests.rs::lyrics_waiting_on_their_queued_stems_are_queued`, `decide_tests.rs::{a_lyrics_job_waits_while_a_peer_has_the_song…
- 1165: The lyrics follow the peer's copy (`peer::follow`, #264)
  - 1172: **The gap:** the lyrics hook asks a peer only for a row the lyrics queue picks.
  - 1180: **Where:** `follow_next`, in the lyrics worker's tick right after the stand-in's look (`supersede_next`), then `LyricsCompleted` for each…
  - 1188: **Cadence:** ONE song per look (the bound).
  - 1191: **Candidates** (pure, `follow::candidates` / `follow::wants`): every video this node's lyrics worker serves (`queue_sql::LYRICS_ELIGIBLE`)…
  - 1208: **The take** (`follow::follow`): `lyrics::kept_local` (an operator's text or ask the queue acts on — an ask only while paid AI is on, #264…
  - 1227: **Passed over** songs are kept in memory against the peer's sha256: a new copy at the peer is looked at at once; a restart forgets them.
  - 1229: **No paid AI:** it only fetches. `adopt_lyrics` gives a row that asks another translation gender version 0, as the hook does; its…
  - 1233: **Visible:** one INFO per followed song, `exchange: followed the peer's lyrics` (`youtube_id`, `peer`, `why`, `rows`, the sha's first 12…
  - 1238: **Not followed:** the stems (they change only with `STEMS_VERSION`, which re-queues them here and the hook takes the peer's); a ★ toggled…
  - 1243: Known limit (the hooks' and the stand-in's too): an operator's Reprocess clicked at this node during a take is cleared by the adoption…
  - 1249: OPEN for phase 2 (SNV listing PP): SNV would follow PP's copies of the same audio too; which node's lyrics may replace which is the phase-2…
  - 1252: Tests: `peer/follow_tests.rs` (two real nodes: a changed copy into every row with the record and the status through the router, the copy…
- 1265: The titles follow the peer's (`peer::follow_title`, #269)
  - 1273: **Where and how often:** `follow_title::follow_next`, in the lyrics worker's tick right after the lyrics follow, so it inherits…
  - 1284: **Candidates** (`follow_title::held_titles` + the pure `candidates` / `wants`): every video this node holds downloaded (a row with…
  - 1315: **The take:** the peer's `/videos` row (`PeerTitle::of`, its sha256 against the catalog entry; a mismatch is a failed take, asked again…
  - 1336: A download run here keeps the title's record
  - 1347: `apply_to_video` is the same two steps
  - 1350: **Visible:** the DEBUG `exchange: followed the peer's title` (`why`, `rows`); a `same` logs one INFO `exchange: this node's title is the…
  - 1358: **Known limits:** a peer's `'manual'` row with `gemini_failed = 1` (none is written since #136's PATCH) is taken with `gemini_failed = 0`…
  - 1364: OPEN for phase 2 (SNV listing PP): which node's titles may replace which is the phase-2 tie-break ("Kinds, versions, jobs").
  - 1366: Tests: `peer/follow_title_tests.rs` (two real nodes: an operator's correction at SNV into every row with the files, the record and the…
- 1384: PP's workers on (MAIN SESSION OPS, after the release with lanes 7–9 reaches PP)
  - 1386: Check PP runs it (`/api/v1/status` version) and its exchange holds: `GET /api/v1/exchange/status` → `node_name: pp`, `config_error: null`…
  - 1390: PATCH PP `{"lyrics_worker_enabled":"true","stem_worker_enabled":"true"}` (phase 0 had them `false`); leave `dub_worker_enabled` as it is.
  - 1392: Watch PP's log for `exchange:` lines and the status's `peers[0].last_read` / `jobs`; `SELECT * FROM peer_fetches` / `peer_waits` on PP's DB…
  - 1394: Live check: a new video in a playlist both sites sync; once SNV has processed it, PP logs `exchange: done with a peer's copy` for its…
  - 1397: The PP lyrics lane (after the release that carries it reaches PP): while SNV runs the new song's stems and lyrics, PP's lyrics log…
  - 1416: The lyrics follow (#264, after the release that carries it reaches PP): `GET /api/v1/exchange/status` → `follow.last_look` set within 15…
  - 1423: An operator's Reprocess at PP (#264, after the release that carries the paid-AI rule of `kept_local` reaches PP): rows 166, 225, 11 and 39…
  - 1432: The title follow (#269, after the release that carries it reaches PP): correct a test title at SNV (an operator PATCH of a song no event…
- 1442: Tests
- 1478: Writing a lane's docs (lane 2: review rounds 7–9 on this alone)

<!-- rules-split 3f19b2c1 d0dd61ee 43732534 f4bd8d2e 429d97eb 9ce6bc9e 7ecef119 3c44cff3 1e1a9380 8b1a2bca d2e12fb0 c88f8015 1c0dca8e 34b1449d 03fffe16 c0fd9e2a 84d00a5e 00af8371 -->

## Newest sections, in full

## PP's workers on (MAIN SESSION OPS, after the release with lanes 7–9 reaches PP)

[… the earlier parts of this section are in the reference file]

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
