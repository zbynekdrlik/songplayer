---
paths:
  - "crates/sp-server/src/playback/nv12_fit.rs"
  - "crates/sp-server/src/playback/preview.rs"
  - "crates/sp-server/src/playback/preview_stream*.rs"
  - "crates/sp-server/src/playback/preview_encoder.rs"
  - "crates/sp-server/src/playback/preview_audio_hold*.rs"
  - "crates/sp-server/src/playback/preview_audio_probe*.rs"
  - "crates/sp-server/src/playback/preview_video_clock*.rs"
  - "crates/sp-server/src/playback/preview_media_clock*.rs"
  - "crates/sp-server/src/playback/preview_feeders_tests.rs"
  - "crates/sp-decoder/src/level_probe*.rs"
  - "scripts/preview_latency_repro.py"
  - "crates/sp-server/src/playback/fmp4_relay.rs"
  - "crates/sp-server/src/playback/pipeline.rs"
  - "crates/sp-server/src/playback/pipeline_paced.rs"
  - "crates/sp-server/src/playback/paced_producer*.rs"
  - "crates/sp-server/src/api/preview.rs"
  - "crates/sp-server/src/api/compression*.rs"
  - "sp-ui/src/components/playlist_card.rs"
  - "sp-ui/src/components/preview_video.rs"
  - "sp-ui/src/components/player.rs"
  - "sp-ui/preview_player.js"
  - "e2e/player-paused.spec.ts"
  - "e2e/player-gpu-preview.spec.ts"
  - "e2e/post-deploy-preview.spec.ts"
  - "e2e/post-deploy-pp-preview.spec.ts"
  - "e2e/pp-preview-gate*.ts"
  - "e2e/post-deploy-pp.config.ts"
  - "e2e/post-deploy-dabing.spec.ts"
  - "e2e/audio-helpers.mjs"
  - "e2e/post-deploy-owner-path.spec.ts"
---

# Dashboard preview — the JPEG thumbnail (#15) AND the live A/V stream (#178)

The dashboard playlist card has TWO preview surfaces sampled from the
already-decoded output. The governing constraint (owner rescope 2026-09-13,
genlock #146–#151) is unchanged: a preview must **never** touch the program
path (the paced delivery to the program bus, `SP-program`'s NDI submit) /
pacing / genlock, add latency, or drop wall fps. (#221 lane 3: a playlist has
no NDI sender of its own; the preview is the only per-playlist picture left
besides the program bus.)

- **#15 JPEG thumbnail** — an opportunistic ≤ 5 fps still, no audio. Kept as the
  fallback thumbnail; served by `GET /api/v1/playback/{id}/preview.jpg`.
- **#178 live A/V stream** — a usable remote monitor (25 fps target, ≥ 15 floor,
  audible WALL MIX incl. karaoke/dub) over `GET /api/v1/playback/{id}/preview.ws`
  (fragmented MP4 over WebSocket → MSE `<video>`). On-demand only: zero cost when
  nobody is watching.

The full text of this rule is in `.claude/rules-reference/preview.md`, which is not loaded automatically: before you change this area, grep that file for the topic, or take the line number from the index, and read that section there.

## Index of the full text (line number: section)

- 20: The offer seam (both taps, ONE call)
- 50: #221 — one monotonic clock: a clock step must never move one input
  - 52: The preview encoder's video and audio count ONE clock, SongPlayer's monotonic `Instant`. No input is ever stamped with the wall clock.
    - 60: Why (the incident, 6.10.2026):
    - 71: A repeated picture is re-encoded differently, so a pixel-exact freeze needs a STARVED encoder (A1).
    - 83: `preview_video_clock.rs::VideoClock`
    - 151: **The feeder glue** (`spawn_video_feeder`, `mutants::skip`, in the same file): drains stale frames at connect, waits `clock.wait_us(now)`…
    - 163: **Log lines:** `preview-vfeed: start … fps=25`, every 10 s `preview-vfeed: written repeated skipped max_burst queued` (`max_burst` = the…
    - 171: **Tests:** `preview_video_clock_tests.rs` (a pause writes nothing and the next picture fills the gap, 30 fps and 24 fps sources, an arrival…
    - 191: **Local proof** (`scripts/preview_latency_repro.py`, dev1 ffmpeg 6.1.1, `--feeder g3 --source testsrc2 --pause-at 14 [--step-ms 1543…
    - 208: Box re-check after a change here:
- 218: Iron rules (BOTH taps)
- 238: Encoder child lifecycle (`preview_encoder.rs`)
  - 240: ONE bundled `ffmpeg` child per WATCHED pipeline.
  - 244: Encoder ladder probed ONCE per process from `ffmpeg -encoders`: `h264_nvenc → h264_qsv → h264_amf → libx264` (libx264 adds `-preset…
  - 249: Child is `BELOW_NORMAL_PRIORITY_CLASS | CREATE_NO_WINDOW` on Windows (never steal CPU from the NDI/emit threads; no console popup).
  - 251: ffmpeg stderr is LOGGED, never discarded (#178 round 3).
  - 257: The pure parts — the arg builder, the ladder selection, the `-encoders` parse — are Linux unit-tested.
  - 261: #184 — the encoder stop never strands a viewer (lifecycle lock)
    - 265: `monitor_loop` saw no viewer past `VIEWER_TTL` → `ViewersGone`, a lock-free 200 ms poll.
    - 267: `run_child` tore the child down. Its init stayed cached until the stop-time reset.
    - 269: `supervise` returned, and only THEN did `EncoderReleaseGuard` release the claim.
    - 272: A viewer that subscribed in that window got the stale init ("viewer connected, sent init segment" 23 ms before "child stopped").
    - 279: The rule (do NOT regress):
    - 281: A run that ended with nobody watching is settled under ONE lock.
    - 298: The relay is never reset under a viewer that may hold its init.
    - 326: The stream is ended BEFORE the claim is released, never after.
    - 337: `EncoderReleaseGuard` is the PANIC backstop only.
    - 345: In the child-exited arm, `supervise` reads `has_viewer()` BEFORE any stream close.
    - 349: The `preview.ws` viewer lines carry `label` (`playlist-N`), so a viewer is tied to its encoder's `preview-encoder` lines.
    - 354: Tests (`preview_stream_tests_lifecycle.rs`, pure, no sleeps): - the window sequence: subscribe → stale init → settle = `Restart`, claim…
  - 368: Three earlier box findings — do NOT regress them (#178)
  - 386: A/V timestamps + alignment (#178 round 3) — PCM is NEVER wall-clock stamped
    - 388: The raw f32le PCM input keeps its SAMPLE-COUNT timestamps.
    - 403: A/V is aligned on OUR side by a silence preroll.
  - 430: Fixed-stereo audio input (`to_stereo`, #178 Round 2)
- 438: fMP4 relay late-join contract (`fmp4_relay.rs`)
- 448: Release code review hardening (0.59.0, #178 items 11–17)
  - 450: `BoxSplitter` poisons above 16 MiB (item 14).
  - 456: `FragmentRelay::reset()` and `close()` (items 17, 12).
  - 466: Encoder-child restart budget + drop guards (`preview_encoder.rs`, items 11, 12).
  - 476: Preview audio continuity (item 15) — SUPERSEDED by #184 round G2.
  - 479: WS keepalive + idle deadline (`api/preview.rs`, item 16).
  - 483: JS append-queue cap (`sp-ui/preview_player.js`, item 13).
- 488: MSE shim contract (sp-ui, #178 Round 2 + round-3 click-to-start)
- 510: #266: the preview is offered only while the pipeline decodes
  - 523: ONE pure rule, `sp_core::player_view::preview_slot(state_known, has_song, state, transport)`
  - 530: `preview_view(slot, preview_on, showing)`
  - 540: `preview_on` ends only on `Idle`
  - 542: Not decided here (left as the design record says):
  - 545: **Tests:** sp-core `player_view_tests_status.rs` (the slot table, the lines, `ends_preview`, the 16-row view table, a pause and a reconnect…
  - 551: **PP's gate** (`e2e/post-deploy-pp-preview.spec.ts`, PP's subset, the `edge` project of `post-deploy-pp.config.ts`): the card of the…
- 565: #279 P3a: a GPU-decoded song offers no preview (until P3b)
- 592: chrome-channel E2E note (#178 Round 2)
- 623: Diagnosing a stuck preview (`readyState 1`, empty `buffered`) on the box
- 638: #184 round F — remote-uplink lag budget + the lag beacon
  - 645: `RELAY_CAPACITY = 4` fragments (2 s), NOT 64 (32 s)
  - 652: **Encoder fits ~1 Mb/s** (`preview_encoder.rs::build_ffmpeg_args`): `-b:v 500k -maxrate 500k -bufsize 500k` + `-b:a 64k` ≈ 0.6 Mb/s (was…
  - 657: The "exactly two fragments per second" invariant is load-bearing.
  - 664: **The lag beacon** (`api/preview.rs::handle_preview_ws`): a 1 Hz `select!` arm (next to the ping arm — both inside the…
  - 676: **Mock lag knob** (`e2e/mock-api.mjs` `previewWss`): sends the same beacon (`fragments sent × 500`) and honours `?lag_ms=<N>` on the…
  - 684: The throttled box test is a BOUNDED, early-exit `expect.poll` — NEVER a fixed soak.
- 694: #184 round G — transport lag: ping/pong RTT + dropping a backlog
  - 705: Application-level ping/pong (the only JS-visible round trip — browsers hide WS control-frame pings).
  - 717: **ONE lag number** (`previewLagS`, exported pure): `onLag` reports the WORST of the round-F beacon lag, the LAST rtt, and how long the…
  - 722: **The reconnect rule** (`shouldReconnect`, exported pure, table-tested in `e2e/preview.spec.ts` node-side): reconnect when the last 2 rtts…
  - 735: **`_reconnect()`** closes the old socket (`onmessage`/`onerror`/`onclose` nulled first, so a late frame or close from it is ignored)…
  - 749: Encoder respawn closes the relay.
  - 761: Server log (`api/preview.rs`)
  - 765: **Mock seams** (`e2e/mock-api.mjs`): the shim forwards `?pong_delay_ms=<N>` from the PAGE url onto the preview WS (like `lag_ms`); the mock…
- 782: #184 — per-deploy pause/seek latency proof of the owner's path
- 811: #206 — never assert on ONE live-audio sample; control the moment + content
  - 813: The preview is 64 kb/s AAC (`preview_encoder.rs`, round F) — it carries NO usable energy above ~12 kHz.
    - 820: The post-deploy suite reads real audio off the preview `<video>` (RMS on the `<video>` element, or a 12–16 kHz band via `captureStream`).
    - 827: Own the session + poll until AUDIBLE — never a fixed wait for "audio is present".
    - 836: Average a band over a window — one snapshot never decides the sign.
    - 840: Content-match a before/after compare by SEEKING to the same position.
    - 849: The pure decision helpers (`audibleStreak`, `averageDb`) live in `e2e/audio-helpers.mjs` and are unit-tested on ubuntu in…
- 853: #184 round G2 — the preview audio is kept on the elapsed (monotonic) time BOTH ways; the owner's path is the acceptance
  - 860: **Two timelines.** The encoder's VIDEO input was wall-clock stamped then (`-use_wallclock_as_timestamps`; since #221 it counts 25 fps of…
  - 867: Why add-only gap fill accumulated lag.
  - 875: The aligner (`preview_stream.rs`, pure + unit-tested + mutation-gated).
  - 894: The feeder logs its alignment
  - 899: Browser reconnect backoff (`preview_player.js`).
  - 913: The owner's path is the ACCEPTANCE for every preview / mixer change
- 941: #184 round G3 — the seam lead is HELD in the feeder, never parked in the socket
  - 952: Each cell: **emit** = fragment carrying the silence arrives − T; **shift** = silence media time − the video media time of T (A/V placement…
  - 967: (Linux dev1; the box is Windows with ffmpeg N-123867 — the socket-size variants emulate its loopback buffers.
  - 972: **The mechanism.** The seam audio LEADS the video by `lead_ms` (1500 ms, `AUDIO_LOOKAHEAD_MS`, on the SDK-clocked path measured here; 210…
  - 988: The rule (do NOT regress):
    - 990: Never park the lead in the socket.
    - 998: Place a block by its ARRIVAL, never by its dequeue.
    - 1010: After SILENCE a block snaps onto its exact target
    - 1026: `MAX_HELD_BLOCKS = 512` is a safety cap only (a normal hold is ~15-80 seam blocks, by packet size); overflow drops the OLDEST held block…
    - 1028: The feeder glue (`preview_encoder.rs::spawn_audio_feeder` / `write_audio`, `mutants::skip`) only moves bytes: it waits `hold.wait_us(now…
    - 1036: **Latency budget after G3:** fader → preview audio ≈ lead 1.5 s (inherent — the WALL hears it 1.5 s later too) + encoder/fragment ~0.4-0.5…
    - 1042: Repro recipe: `python3 scripts/preview_latency_repro.py --ffmpeg <ffmpeg> --feeder g2|g3 [--sndbuf 65536 --audio-url-query…
- 1051: Stage level probes (#184 G4)
  - 1066: `set_mix` extends `mixer console memory changed …` with `song_gains_id=` `dub_gains_id=` `dub2_gains_id=` — the ids of the control's three…
  - 1074: Reading them (faders at 0, verified by `GET /api/v1/mix`):
  - 1076: No `stem-mix level` line at all for the playing video
  - 1082: A dub video whose line says `label=song-3:`
  - 1086: `targets` at 0 but `applied` not → the ramp.
  - 1087: `applied` 0 and `rms_dbfs` at the floor, but `preview-tap` high → the preview is not fed by this reader (or the loss is between the reader…
  - 1089: `preview-tap` at the floor, `preview-afeed` high → the feeder / `AudioHold`.
  - 1090: `samples` per second at `stem-mix` ≫ at `preview-tap` → read-ahead growth in `SplitSyncedDecoder::next_synced` (fixed G5, see…
  - 1092: The first seam that does NOT drop to the floor (≈ −180, or at least far below the speech level) is where the gain is lost.
  - 1094: The `preview-tap` window re-opens on the first block after an unwatched gap (`LevelProbe::restart_if_idle`), so its `window_ms` never spans…
  - 1097: Volume: the `stem-mix` line runs for every playing StemMixReader (1 line/s per pipeline, up to ~6 lines/s with every output playing).
  - 1100: Pull them from the box log:
  - 1106: The post-deploy owner-path spec now confirms each fader drag on the SERVER (`GET /api/v1/mix` dub memory = the dragged value within 5 s…
- 1111: #387 — the dashboard's own polls count against the remote link

<!-- rules-split 15dea920 9b94368b 765746c2 01b608f7 2b32d88e 3d1b5fbc 9ce6bc9e 1ae7e4f8 afe27aac 5dd50e10 9965e1bc 945695a8 3fd6059a f3d20a2c 5ab79cd9 54d71850 d912643c 2d6abb58 97bd44f6 5ef2e6c2 265eb2ab f28ec609 11b9ae6b aa620114 9e1e26a8 2cb14bef 586b57af 5c0b31cb 32e62283 448e2c87 05d638dc -->

## Newest sections, in full

## #184 round G3 — the seam lead is HELD in the feeder, never parked in the socket

**The rule (do NOT regress):**

[… the earlier parts of this section are in the reference file]

- Repro recipe: `python3 scripts/preview_latency_repro.py --ffmpeg <ffmpeg>
  --feeder g2|g3 [--sndbuf 65536 --audio-url-query recv_buffer_size=65536]
  [--stall-every 3 --stall-ms 700 --nice --cpu-hogs 3] --duration 40
  --switch-at 25` (BtbN linux64 master builds match the box's ffmpeg family).
  The table above used `--lead-ms 1500` (the default is now the paced 210)
  and the wall-clock-stamped video feeder; since #221 the script's video
  feeder and args mirror `preview_video_clock.rs` (`--pause-at`, `--step-ms`,
  `--source`).

## Stage level probes (#184 G4)

Once a second each audio seam logs the RMS of what passed it, so a fader that
"does nothing" is located by reading the log, not by guessing. All three measure
with `sp_decoder::LevelProbe` over `sp_core::audio_level` (RMS in dBFS, full-scale
square = 0, full-scale sine ≈ −3.01, silence = the floor **−180.0**), so the
numbers compare directly across the seams. Observability only — no gain, mix,
pacer or NDI path changes.

| Line (INFO) | Seam | Fields |
|---|---|---|
| `stem-mix level … label=` | `sp_decoder::StemMixReader::next_samples` (target `sp_decoder::audio::stem_mix`) — what the reader EMITS, post-gain | `rms_dbfs`; `targets=[..]` = the atomics' values now, `applied=[..]` = the ramped gains in use (2 decimals, stream order: song-3 `[orig,voc,inst]`, dub-4 `[orig,voc,inst,dub]`, dub-2 `[orig,dub]`); `gains_id=0x…` = address of the reader's first target `Arc`; `samples` / `blocks` / `window_ms`; `label` = `song-3:` / `dub-4:` / `dub-2:` + the audio file stem |
| `preview-tap level … stream=playlist-N` | `StreamShared::offer_audio` — the post-mix stereo block OFFERED to the preview | `rms_dbfs`, `samples`, `blocks`, `dropped` (channel full), `window_ms`. **Only while a viewer is connected** — the no-viewer fast path (iron rule 1) never touches the probe, so no line = nobody watching |
| `preview-afeed level … stream=playlist-N` | `preview_encoder::write_audio` — what is WRITTEN to ffmpeg | `rms_dbfs` of the real samples only; `pad_ms` = silence written instead (preroll + `AudioHold` pads), never mixed into the RMS; `samples`, `blocks`, `window_ms` |

`set_mix` extends `mixer console memory changed …` with `song_gains_id=`
`dub_gains_id=` `dub2_gains_id=` — the ids of the control's three live sets. The
control is a process-global `OnceLock` whose atomics are written in place, never
swapped, so these ids are constant for the process; what a reader's `gains_id`
tells you is WHICH set it reads (song / dub / dub2 — e.g. a dub video reading
the SONG set ignores the dub memory), not whether the set was replaced. The
deciding evidence for the values is `targets=` against `GET /api/v1/mix`.

Reading them (faders at 0, verified by `GET /api/v1/mix`):

- **No `stem-mix level` line at all for the playing video** → a plain
  `SymphoniaAudioReader` is playing (PlainMix, or a fallback — look for a
  `… open failed — falling back to …` / `stems present but unreadable` WARN
  from `stems/reader.rs`).
  It reads no gains, so full-level audio is expected: the cause is the
  reader choice, not the gain path.
- **A dub video whose line says `label=song-3:`** → the 4-stream dub open
  failed and it fell back to the 3-stream song reader (`gains_id` = the
  `song_gains_id`), which follows the SONG memory: a dub memory of `{0,0,0}` is
  ignored.
- `targets` at 0 but `applied` not → the ramp.
- `applied` 0 and `rms_dbfs` at the floor, but `preview-tap` high → the preview
  is not fed by this reader (or the loss is between the reader and the tap).
- `preview-tap` at the floor, `preview-afeed` high → the feeder / `AudioHold`.
- `samples` per second at `stem-mix` ≫ at `preview-tap` → read-ahead growth in
  `SplitSyncedDecoder::next_synced` (fixed G5, see `karaoke-stems.md`).
- The first seam that does NOT drop to the floor (≈ −180, or at least far below
  the speech level) is where the gain is lost.
- The `preview-tap` window re-opens on the first block after an unwatched gap
  (`LevelProbe::restart_if_idle`), so its `window_ms` never spans the time
  nobody watched. `dropped` counts only a FULL channel.
- Volume: the `stem-mix` line runs for every playing StemMixReader (1 line/s
  per pipeline, up to ~6 lines/s with every output playing).

Pull them from the box log:

```powershell
Select-String -Path C:\ProgramData\SongPlayer\songplayer.<date>.log -Pattern 'stem-mix level|preview-tap level|preview-afeed level|mixer console memory changed'
```

The post-deploy owner-path spec now confirms each fader drag on the SERVER
(`GET /api/v1/mix` dub memory = the dragged value within 5 s, else "fader PATCH
never reached the server") before it measures any silence — the 24.9 00:17
attempt was void because the faders were off-screen and nothing was PATCHed.

## #387 — the dashboard's own polls count against the remote link

A preview watched over ~1 Mb/s shares the link with the page that shows it.
Every dashboard page polls `GET /api/v1/ndi/health` (28 KB) and `GET
/api/v1/program` (10 KB) once a second: ~350 kbit/s uncompressed next to the
~570 kbit/s preview. Under the throttled spec the preview's backlog grew past
3 s in ~12 s on EVERY run, the shim reconnected (`shouldReconnect`, RTT rule)
and held the picture; on 12.12. that hold fell 1.8 s after the mixer preset
click and failed the gate (A/B/A/B on the box: max RTT 9.98 / 0.37 / 7.47 /
0.33 s, dashboard page vs a page with no polls).

- **The API's JSON goes out gzipped** (`api/compression.rs`: tower-http
  `compression-gzip`, the `JsonAnswers` predicate = `application/json` of at
  least 1 KiB, nothing else, so no media, picture, peer artifact or app file
  is compressed on the wall's PC; tower-http skips ranges and encoded
  answers; a client with no `Accept-Encoding` — the peer client, reqwest
  without its gzip feature, plain `curl` — gets the plain body). gzip -6:
  ndi/health 28 347 → 2 140 B, program 9 872 → 3 390 B.
- **A new 1 Hz poll or a bigger polled answer is a link-budget change.**
  Measure what a page downloads with CDP (`Network.loadingFinished`
  `encodedDataLength` + `webSocketFrameReceived`, per endpoint, 20 s) before
  and after, next to the preview's ~570 kbit/s.
- **A burst backs the link up as well (22.12.2026):** a pause used to reach
  the encoder whole on resume and reconnected the shim; the media clock cuts
  it (#221 section above, "A gap is counted for half a second only").
- **The throttled spec asserts ONE `preview.ws` for its run** (`page.on
  ("websocket")`): a reconnect there is the link backing up, never a pass.
- Box probes used (kept on #387): an in-page RTT probe under CDP emulation
  (`{"ping": t}` → `{"pong": t}` once a second) and a node `ws` client that
  measures the encoder's real output (558 kbit/s, fragments 12–62 KB).
