# SongPlayer

SongPlayer plays the church's YouTube playlists on a Windows PC during services: songs with
synced lyrics, presentations, uploaded video and a notebook screen share. It is a Tauri 2 app
with a Leptos dashboard and an embedded Axum server on port 8920 (API under `/api/v1/`).
Operators use the dashboard and a Stream Deck (Companion).

What it feeds, live:

- NDI `SP-program`, its only NDI sender, always 1920×1080.
- Spout `SP-program-MAX` (3840×2160) and `SP-program` for Resolume Arena, which drives the LED wall.
- Lyrics and song titles into Arena text clips and into Presenter.
- Program audio over VBAN, ASIO and native Dante to the sound desk and the band's in-ears.

It runs on two PCs, each with its own database and settings:

| Node | Box | Gets |
|---|---|---|
| SNV | `songs-snv`, 10.77.9.26 (`songs-snv.lan`) | every green push to `dev` and `main` |
| PP (Poprad) | `resolume-pp` | `main` releases only |

SNV moved to `songs-snv` on 31.12.2026; its old PC, `resolume-snv` (`win-resolume`), is erased and sold, so
what a rule measured there is history. Both PCs also run Resolume Arena. Neither runs OBS any more. The app is
`MediaPlayer` (exe, installer, Windows task): `C:\Program Files\MediaPlayer` on PP, `E:\SongPlayer\app` on
`songs-snv`. Its data is in `C:\ProgramData\SongPlayer` (`songplayer.db`, `cache\`, `tls\`).

`songs-snv` is shared with wall-songs, wall-bridge and dasio's Dante card: no restart of it without the owner's
yes, its Windows settings are dasio's (`setup-prod-pc.ps1` never runs there), SongPlayer keeps to processors 4-11.

## Commands

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo check --target wasm32-unknown-unknown -p sp-core
cd sp-ui && trunk build --release                             # dashboard, written to dist/
cd e2e && npm ci && (node mock-api.mjs &) && npx playwright test   # needs dist/
cd src-tauri && cargo tauri build                             # full app, Windows
pytest scripts/tests eval/lyrics/tests eval/dubbing/tests     # Python side
./scripts/sync-version.sh                                     # after every VERSION change
```

`sp-ui` and `src-tauri` are outside the Cargo workspace. The Windows-only code (Media Foundation,
Direct3D, Spout, ASIO) is compiled and tested only by the CI job `Build (Windows)`, so a green
Linux run says nothing about it.

## Version and release

- `VERSION` is the source; `sync-version.sh` copies it into the manifests and both lock files.
- `dev` carries `X.Y.Z-dev.N`. Set it to `X.Y.Z` before the release PR, because CI refuses a PR to
  `main` with a `-dev` version. After the merge, `dev` goes to the next `X.(Y+1).0-dev.1`.
- A `fix(#N)` commit needs an earlier `test(#N)` commit, or `[no-test: <reason>]` in its body
  (`scripts/check-red-green-order.sh`). CI checks this on every push to `dev`.
- No `.rs` file may exceed 1000 lines, and no workflow may contain `continue-on-error`. CI checks both.

## Deploy and how to see it worked

- `ci.yml` deploys to SNV after the `Gate` job and then runs the post-deploy Playwright suite on the
  box. A `dev` run takes about 45 to 100 minutes.
- `deploy-pp.yml` deploys a green `main` run to PP. A dev build reaches PP only by dispatching that
  workflow with the CI run id.
- The deploy job first waits for the rig lease shared with camera-box, so a long wait there is not a
  hang. A job that stays `queued` over 2 minutes means the runner or the PC is off: tell the owner.
- Proof: `GET http://10.77.9.26:8920/api/v1/status` reports the new version, the job
  `E2E Tests (songs-snv)` is green, and the changed feature works on the box.
- `https://spsnv.newlevel.media`: from outside 302 to a Cloudflare login, on the church LAN (dev1 too) the box itself with 200. Both are healthy.

## Limits and owner decisions

- **Live PC.** Heavy background jobs once rebooted it. They run at `BELOW_NORMAL` priority and
  contained; every spawned process uses `CREATE_NO_WINDOW`, so no console opens on the wall.
- **Never force-kill OBS** (its restore dialog then blocks the next start). Force-killing SongPlayer
  needs the owner's approval, because the wall can go dark. A killed SongPlayer comes back by itself
  unless `sp-keeper.exe` is ended first. A hung Arena may be killed.
- **Local models run on `songs-snv`**, in the venvs under `cache\tools\`, not on another machine.
- **Never recreate an NDI sender to "recover" a receiver.** NDI runtime mDNS binding is
  process-global and two senders cannot share a name in one process, so it cannot work. Only the
  `ndi-runtime` supervisor re-initialises NDI, and only when the PC's addresses change.
- **NDI must never appear on the Dante network** (owner, 18.12.2026).
- **Never enforce a display or Resolume setup on the box.** The operator's own setup is the truth;
  the wall check only reports (owner).
- **SongPlayer never changes Windows settings;** only `scripts/setup-prod-pc.ps1` does, in a deploy.
  Defender's real-time scan is off on these PCs because it caused audio pops.
- **No paid AI on PP** until the owner allows it (`paid_ai_enabled` is off there).
- **Do not bump `LYRICS_PIPELINE_VERSION`** (`crates/sp-server/src/lyrics/mod.rs`) without the
  owner's approval: it reprocesses the whole catalogue. Re-run only the affected songs with
  `POST /api/v1/lyrics/reprocess {"video_ids":[…]}`; the wall keeps the old lyrics meanwhile.
- **One way to switch the program:** `POST /api/v1/program/cut`, contract in `docs/control-api.md`.
- **Post-deploy tests share the live wall.** They park on `sp-slow` or another quiet `sp-*` scene,
  never on `sp-fast`, `sp-warmup` or `sp-90s` (a cut to `sp-90s` stops all background jobs for up to
  4 hours), and they restore the scene they found.
- **`sp-core` stays WASM-safe:** no tokio, no file or OS access.
- Audio is normalised to −14 LUFS once, at download, and stays lossless FLAC up to the outputs.
  YouTube video streams are never re-encoded.

## Playbook router

Read the rule file of an area before you change it. Claude Code loads it by itself when a matching
file is read; another program has to open it.

Server and data
- Rust workspace conventions → `.claude/rules/rust-workspace.md`
- startup and status locks → `.claude/rules/server-startup.md`
- database migrations → `.claude/rules/db-migrations.md`
- secret settings and masking → `.claude/rules/settings-masking.md`
- crash diagnostics → `.claude/rules/crash-diagnostics.md`
- restart after a crash, `sp-keeper.exe` → `.claude/rules/restart.md`
- production PC environment check → `.claude/rules/prod-environment.md`
- heavy child processes → `.claude/rules/heavy-containment.md`
- background hold during a service → `.claude/rules/background-hold.md`
- exchange between SNV and PP, PP deploy → `.claude/rules/peer-exchange.md`
- LAN name `sp.local`, Dante guard → `.claude/rules/lan-mdns.md`
- the node's own HTTPS → `.claude/rules/web-tls.md`
- control API and Companion → `.claude/rules/control-api.md`

Songs and downloads
- a song's file set → `.claude/rules/song-files.md`
- cache clean-up → `.claude/rules/cache-sweep.md`
- songs removed from a playlist → `.claude/rules/playlist-membership.md`
- blocked songs → `.claude/rules/song-block.md`
- song title and artist providers → `.claude/rules/metadata-providers.md`
- in-place video upgrade and repair → `.claude/rules/video-upgrade.md`
- YouTube cookies and bot check → `.claude/rules/youtube-cookies.md`
- yt-dlp process environment → `.claude/rules/yt-dlp-spawn-env.md`
- presentations and uploads → `.claude/rules/presentations.md`

Playback and program output
- program bus and `SP-program` → `.claude/rules/program-bus.md`
- scene transitions → `.claude/rules/program-transition.md`
- pacing, timecodes, clock steps → `.claude/rules/genlock.md`
- playback pipeline tests → `.claude/rules/pipeline-testability.md`
- video decoding → `.claude/rules/video-decode.md`
- videos that fail to open → `.claude/rules/open-failures.md`
- GPU compositor and Spout → `.claude/rules/gpu-max.md`
- decode bench → `.claude/rules/diag-bench.md`
- test item, frame burn, wall frame gate → `.claude/rules/test-item-burn.md`
- receiving NDI, the SDK half → `.claude/rules/ndi-receive.md`
- NDI health, OBS client, A/V gate → `.claude/rules/obs-ndi-health.md`
- notebook and iPhone screen share → `.claude/rules/screen-share.md`
- Resolume Arena driver → `.claude/rules/resolume-driver.md`
- LED wall report → `.claude/rules/wall.md`

Audio
- outputs: VBAN list, ASIO, Dante, gain, low latency → `.claude/rules/audio-outputs.md`
- VBAN sender → `.claude/rules/vban-out.md`
- playlist volume and EQ → `.claude/rules/playlist-audio.md`
- audio fault ledger → `.claude/rules/audio-faults.md`
- karaoke stems → `.claude/rules/karaoke-stems.md`

Lyrics, dubbing and AI
- lyrics on the wall and in Presenter → `.claude/rules/lyrics-display.md`
- reference text and transcripts → `.claude/rules/lyrics-reference-text.md`
- Slovak wording check → `.claude/rules/lyrics-register.md`
- lyrics Python environment → `.claude/rules/lyrics-bootstrap.md`
- Python worker tests → `.claude/rules/lyrics-worker-tests.md`
- lyrics evaluation backends → `.claude/rules/lyrics-eval-backends.md`
- dubbing → `.claude/rules/dabing.md`
- dubbing evaluation → `.claude/rules/dubbing-eval.md`
- text AI through OpenRouter → `.claude/rules/text-ai.md`
- paid AI switch → `.claude/rules/paid-ai.md`

Dashboard, CI and tests
- dashboard UI and the e2e mock → `.claude/rules/sp-ui-frontend.md`
- the app's own window, its file dialog → `.claude/rules/app-window.md`
- dashboard WebSocket → `.claude/rules/dashboard-ws.md`
- dashboard preview → `.claude/rules/preview.md`
- usage log → `.claude/rules/ui-usage.md`
- CI workflows, rig lease, mutation gate → `.claude/rules/ci-workflows.md`
- program state in post-deploy tests → `.claude/rules/post-deploy-program-state.md`
- OBS MCP gateway → `.claude/rules/obs-mcp-gateway.md`
- rig-service contract for dcontroller → `.claude/rules/rig-service.md`

Skills (`.claude/skills/<name>/SKILL.md`), loaded by name: `resolume-pc-ops` before any work on either box, `lyrics-pipeline` for lyrics
processing, `lyrics-verify` for checking songs on the wall, `lyrics-eval` for comparing models,
`ci-discipline` for CI jobs and tests. Older text: `.claude/rules-reference/claude-md-2026-12.md`.
