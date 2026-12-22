---
paths:
  - "crates/sp-core/src/genlock*.rs"
  - "crates/sp-core/src/clock_health*.rs"
  - "crates/sp-server/src/playback/wallclock*.rs"
  - "crates/sp-server/src/playback/fleet_shift*.rs"
  - "crates/sp-server/src/playback/clock_health*.rs"
  - "crates/sp-server/src/playback/pacer*.rs"
  - "crates/sp-server/src/playback/audio_grid*.rs"
  - "crates/sp-server/src/playback/submitter*.rs"
  - "crates/sp-server/src/playback/paced_*.rs"
  - "crates/sp-server/src/playback/pipeline_paced*.rs"
  - "crates/sp-server/src/playback/proc_mem*.rs"
  - "crates/sp-server/src/playback/loop_stats.rs"
  - "crates/sp-server/src/playback/frame_buf.rs"
  - "crates/sp-decoder/src/frame_pool.rs"
  - "crates/sp-decoder/src/split_sync*.rs"
  - "crates/sp-server/src/process_residency*.rs"
  - "crates/sp-server/src/playback/lock_state*.rs"
  - "crates/sp-server/src/playback/pacing_stats.rs"
  - "crates/sp-ndi/src/**"
---

# Genlock (NDI outputs locked to the fleet clock) — #146–#151

The full text of this rule is in `.claude/rules-reference/genlock.md`, which is not loaded automatically: before you change this area, grep that file for the topic, or take the line number from the index, and read that section there.

## Index of the full text (line number: section)

- 5: #221 lane 3 — read this first: one NDI sender, pacing the only path
  - 14: the SDK-clocked path and its switch: `pipeline::decode_and_send`, the `genlock_pacing` setting (`sp_core::config`)…
  - 17: the #192 wall-clock audio emitter and its round-4 video catch-up (`audio_emitter.rs`, `audio_edge_fade.rs`, `pipeline_audio.rs`…
  - 20: the #151 burn-id overlay (`burn_overlay.rs`, `ndi_burn.rs`, `sp_core::genlock::burn`, `POST /api/v1/ndi/burn`, `burn_on`) — #228 brought…
  - 24: the per-playlist submit side: `submitter_paced.rs` (`paced_handoff`), `NdiSender::twin`, the `send_video_async` call gauge…
  - 30: Pacing is the only path (the owner's rule, #147 comment 5812898277: pacing stays ON).
  - 35: Normative contract: zbynekdrlik/camera-box#1294 (§1–§8).
  - 38: Timecodes are UTC in **100 ns units since the Unix epoch**; video = `floor_boundary_100ns` on the fixed grid (`GENLOCK_GRID_FPS`), FLOOR…
  - 44: `clock_ok = is_locked && mode ∈ {LOCK, NANO}` from dantesync `127.0.0.1:8898/status`; unreachable → `no dsync`, never blocks playback.
  - 46: Acceptance is on the RECEIVER (`genlock-fifo audit … locked=1`, camera-box #1300), never our own counters.
  - 48: Pacing (#147) runs on the exact-rational 100 ns grid: sleep target from `strict_next_boundary_100ns`, stamp = the serviced boundary, never…
  - 57: Playback ≠ capture (lane 3, 0.47.0-dev.13): catch-up advances the serviced boundary ONE slot per `service()` call, but each emitting call…
  - 72: Producer/consumer decode split (#147, 0.51.0-dev.2, box test 4→5): a ONE-frame synchronous look-ahead inside `Pacer::prepare` on the emit…
  - 94: Box test 5 (0.51.0-dev.2, stems child RESIDENT 3.96 GB): the split SOLVED the decode contention — `resyncs 0`, `lag 0`, `prep_p99 0.4 ms`…
  - 104: Submit-thread output split (#168, 0.54.0-dev.1): the symmetric twin of the #147 decode split, moving the NDI submit OFF the emit thread.
  - 137: Submit-call cost gauge (#168 round 2) and the burn-id QR overlay (#151): DELETED with the per-playlist senders (#221 lane 3, the top…
  - 143: Dashboard genlock indicator (#150→#164→#176): the header `GlobalLockBadge` (`sp-ui/src/components/ndi_health.rs`) is **ALWAYS visible**…
  - 165: SDK-clocked wall-clock AUDIO emitter (#192, rounds 1–5) and the round-4 video catch-up (`av_catchup.rs`): DELETED (#221 lane 3, the top…
  - 174: Allocation-free steady state (#203, round 2a): the wall's page-fault storm under a resident heavy child was the per-frame `Vec<u8>`…
  - 190: Round 5 (#192): a SEEK must not deliver pre-target frames.
- 200: Allocation-free playing steady state — the recycling frame pool (#203 2b)
- 231: Paced measurement session (#168 round-4 recipe)
  - 237: The default heavy block is now 3 logical cores
  - 242: Pacing is ON in production permanently
  - 251: Change containment mid-session.
  - 256: **The no-child control:** `stem_worker_enabled=false` + `lyrics_worker_enabled=false`.
  - 257: **Read the grid per minute** from `C:\ProgramData\SongPlayer\songplayer.<date>.log`: `pipeline: loop-stats ndi_name="SP-slow" ……
  - 262: Trust the window only if the child is PRODUCTIVE.
  - 266: MCP-shell traps (learned the hard way, round 4)
  - 276: The calibrated LOCKED/DEGRADED rule (#168 round 6, #149 classifier)
    - 290: **Late threshold** `LATE_DEGRADED_PERMILLE = 250` (25 % of slots): DEGRADED "late > 25 % of slots in 60 s" once `late_w * 1000 > 250 *…
    - 292: **Repeat threshold** `expected_repeat_permille(source_fps, grid) + REPEAT_MARGIN_PERMILLE(100)`: DEGRADED "repeats above the fps conversion…
    - 306: Calibration (22.9.2026, SP-slow 24 fps on the 30-fps grid, 1 800 slots/min):
    - 309: Standby repeats are by design; `decoding` gates the repeat rule (#150).
    - 322: The window starts over on a resume or a seek (#150, ROZHODNUTÉ 5984539219).
    - 357: Reading the badge during a soak:
- 365: #147 round 9 — memory residency
  - 377: The two settings
    - 388: `sp_min_working_set_mb` — SongPlayer's hard minimum working set.
    - 416: `heavy_max_working_set_mb` — the heavy child's working-set cap.
  - 437: Log fields
  - 476: Box A/B window recipe (pacing ON in every window)
- 512: #147 round 10 — no per-frame allocation churn
- 589: #147 round 11 — one lock per NDI sender, and the full task token
- 646: Paced audio is pinned to the picture by MEDIA TIME (#148 design v2)
  - 657: `to_paced_frame` puts each chunk's 0-based media time (`(ts_ms − pts_offset_ms)·10⁴`) in `AudioFrame.timecode_100ns`.
  - 662: `AudioGridBuffer` has a media HEAD in samples, taken from the first TIMED push after `clear()`.
  - 665: Audio is pushed when a frame is PULLED
  - 669: The paced decoder reads a 250 ms audio cushion (#148 v4).
  - 705: The anchor is local, on the DUE boundary
  - 739: **Two re-align kinds.** - A NEW map forgets the anchor (`AvAlign::realign`): `anchor()` (play/seek/new song) and a `Reanchored` lag…
  - 753: **Continuous correction** (`correction_for`) is the ONLY controller.
  - 763: Untimed audio (tests / frames with `timecode_100ns: None`) plays as a plain FIFO.
  - 765: Telemetry is on `PacingStats` (`/api/v1/ndi/health` `pacing`), not `audio`: - `av_align_err_ms` — head − expected at the last productive…
  - 774: Tests encode each sample's own media index in its VALUE (`pacer_tests_av_align.rs`: `enc(s) = s + 1e6`, silence = 0.0).
- 779: The WallClock anchor never steps the wall (#147, design comment 5827410168)
  - 781: **The defect.** The box relatched 6× in one 20 s A/V take (SP-slow `relatches` 0 → 6, `av_corrections` 1 → 200) while dantesync only slewed…
  - 794: **The rules now** (`playback/wallclock.rs`, pure math in `wallclock_anchor.rs`):
    - 797: **Bracketed sampling.** Every anchor reads `m1 = Instant::now(); utc; m2 = Instant::now()` up to 8 times (`ANCHOR_MAX_ATTEMPTS`) and keeps…
    - 807: **Bounded update.** A resample measures `delta = sample.utc − wall(sample.instant)`. - |delta| ≤ 1 ms (`ANCHOR_MAX_STEP_100NS`) applies…
    - 814: A confirmed step is FOLLOWED in one event, in either direction (#147, design records 5845527884 (forward) and 5850063723 (backward)).
    - 861: The step probe follows a date step at the boundary it lands (#224, design record 5890605448).
    - 927: **Never backward.** A negative applied correction is a HOLD: the new anchor is `(instant + |applied|, wall(instant))`.
    - 1029: **Telemetry.** These are the PACER's wall clock (the one that stamps and paces): - `wall_anchor_max_step_us` — the largest MEASURED…
    - 1054: **What to read on the box.** `wall_anchor_max_step_us` in the hundreds of µs is dantesync slewing.
    - 1069: **Layout.** `PacingStats` lives in `playback/pacing_stats.rs` (split out of `ndi_health.rs` for the 1000-line cap) and is re-exported from…
- 1072: The pacer commits one slot ahead (#289 step 1)
- 1128: Emit lateness, bucketed (#289 step 0)
- 1149: `av_frame_offset` — SongPlayer's own emitted A/V relation (#148 v5)
- 1219: Standby = the same paced path as playing (#147, design comment 5841796900)
  - 1221: **The defect.** The cg OBS receiver read `recv-timing cap_avg` for `sp-slow_video` at ~32 ms while SongPlayer was idle and ~15 ms while it…
  - 1230: **The rule.** On the paced path every boundary is the same audio + video pair, whatever the state:
    - 1233: One audio block per standby boundary.
    - 1244: The EOS tail rides standby boundaries, never an audio-only send.
    - 1271: The idle fill uses the playing path's submit thread.
    - 1278: No sync `send_video` and no BGRA.
    - 1284: Tests:
    - 1286: `pacer_tests_standby.rs` (over `FrameSubmitter` + `MockNdiBackend`, the real-wire rig): - idle, paused and playing boundaries produce the…
    - 1298: `submitter_tests_standby.rs`: `SP-program`'s cached NV12 black.
    - 1299: `pacer_tests_preroll.rs`: - a slow decoder open is filled with standby pairs (b(1)…b(9) contiguous, the song from the boundary after…
    - 1310: One path for the shared-picture standby.
    - 1318: **Song-change gap WARN.** `decode_and_send_paced` WARNs `paced: song change left > 8 boundaries unserviced (grid resync)` when its pre-roll…
    - 1325: Never "fix" a song-start re-latch by dropping the standby audio, or by sending standby from another thread or in another format.
  - 1329: The song-start pre-roll (ROZHODNUTÉ 5842127369).
  - 1372: **Mutation-gate shape.** `preroll` uses `let … else`, never a `match` with a `_` arm.
  - 1376: Between songs: see the next section.
  - 1382: **Box acceptance** is read from camera-box's audit:
- 1393: The paced output services every boundary between scopes (#147, design record 5845527884)
  - 1395: **The rule.** A paced pipeline has ONE submit thread for its whole life (`paced_output.rs::PacedOutput`), never one per song or idle…
  - 1458: **Telemetry** (`SubmitCounters` → `merge_pacing_stats` → `PacingStats`, on `/api/v1/ndi/health` `pacing` and the `ndi: genlock` line):
  - 1474: **Tests** (`paced_output_tests.rs`, single-threaded over a recording sink, the `Recorder` of the bus delivery since #221 lane 3, on ONE…
  - 1488: **Box acceptance** (#148 A/V series): across the E2E scene cuts the `ndi: genlock` line reads `song_change_unserviced_slots=0`, and…
- 1492: Every audio block is stamped on its boundary (#224)
- 1520: A song's natural end plays out every sample; underruns by phase (#257)
  - 1522: The finding (SNV 12.10.2026, the #257 ledger's first deploy):
  - 1547: **The fix:**
  - 1568: **Phases** (`AudioStats.underruns_start` / `_mid` / `_end`, `underruns` = the sum; `/api/v1/ndi/health` `audio`, the ledger's…
  - 1578: Audio past the picture plays on the held last frame (#257 step 2)
    - 1580: **The finding** (an independent review of 26a5508d, confirmed on SNV): the decoder read audio only up to the last frame's pts +…
    - 1589: **The rule** (the owner: no audio sample may be lost): a song ends when its AUDIO has played.
    - 1648: **Tests:** `pacer_tests_song_end.rs` (the real `open_paced_decoder` and `DecodeProducer` running up to the 12-item queue ahead, the emit…
    - 1667: Box check after the deploy:
- 1684: A blocked video read never starves the audio (#318)
  - 1686: **The finding** (SNV 13.11.2026, A/B/A on #318): a GPU display reconfiguration (wall-bridge's Display.Core acquire) held Media Foundation's…
  - 1695: **The rule:** the audio never waits for the picture.
    - 1697: The video reader has its own thread
    - 1742: The producer waits for the picture only until it is due
    - 1752: **A late step** (`SplitSyncedDecoder::next_late`): the held picture again (an `Arc` bump, a ring frame itself) at the next source-cadence…
    - 1760: The stall itself is bounded too
    - 1765: The picture catches up, the audio never pauses:
    - 1770: A run that meets the video's end (#320):
    - 1780: Log: one WARN `paced producer: the next picture is late - the audio goes on on the held picture (#318)` per run, one INFO `the late run…
    - 1784: **Tests:** `pacer_tests_video_stall.rs` (the real decoder, producer, rule and pacer on the virtual boundary clock: a ~1 s stall at 30 / 60…
    - 1794: **Box check:** through an announced, graceful wall-bridge restart on the hardware-decode side, `/api/v1/ndi/health` `audio.underruns_mid`…
- 1800: Merge gate for pacing/decode/NDI/audio changes: the post-deploy A/V gate (#147)
- 1807: A date step RELABELS time, it does not move content (#224 part 2)
  - 1817: One continuous internal TIMELINE; fleet labels only at the NDI wire.
  - 1824: **`WallClock`** keeps its UTC anchor/probe/resample/confirm logic; the UTC anchor takes the whole S (`WallClock::regrid`).
  - 1833: **The registry** `fleet_shift::FleetShift` (process-wide `global()`, a `OnceLock`; `WallClock::system()` uses it, `WallClock::new` builds a…
  - 1852: Joining the fleet: the published line
  - 1877: **The wire edge** is `FrameSubmitter::submit_frame_at_boundary_owned`: the pair's internal boundary b becomes `floor_boundary(b + D(K_F))`…
  - 1890: **What each output does** (pinned in virtual time): - pacer: the boundary after the step comes r early (ONE interval shrinks by r), content…
  - 1906: Readers that compare realtime with stamps read the timeline
  - 1910: Logs and API fields that SHOW a stamp show the WIRE stamp
  - 1918: **Telemetry**: `PacingStats.fleet_shift_slots` (the pacer wall's K) and `last_regrid_remainder_us` (its last r), also on the `ndi: genlock`…
  - 1922: **K accumulates** over the process lifetime (the net of every step; a restart = a deploy resets it to 0).
  - 1925: **Tests**: `fleet_shift_tests.rs` (the table, the knife-edges, a sweep of 0 ≤ r ≤ one slot, the wire mapping, the registry)…
  - 1936: **Box acceptance** at a controlled camera-box step of each sign: every wall logs the same `shift_slots` and ~the same `remainder_us`; the…
- 1943: A source the grid does not divide is BLENDED, never repeated (#251)
- 1988: A picture is due within the rounding of its time (#381)

<!-- rules-split eb46af9b 34c8ec35 9ce6bc9e 66428e73 7b184ae2 61cd03d0 d277a387 edeb48b5 02db3200 fb3f9052 484d955a acb0a48a 072fe0e8 f3f6bd14 c90d41cf 58364dce 3a765016 4e881220 -->

## Newest sections, in full

## A source the grid does not divide is BLENDED, never repeated (#251)

[… the earlier parts of this section are in the reference file]

- It emits through `PacedSink::emit_blended(video, FrameBlend, …)`, whose
  DEFAULT is `emit` (a sink that only shows frames sees what it always
  saw). `HandoffSink` puts the blend on `SubmitJob::blend` (an `Arc` bump of
  the next frame, live like any decoder pair).
- The PROGRAM paints it (`program-transition.md`'s fade machinery, no new
  kernel): `ProgramOutput::source_picture` = `Canvas::fade(shown, next, w)`
  (one fused pass on the band pool), MAX = `MaxJob::Fade { from: shown, to:
  next }` (the GPU's two quads). A transition window ignores the partners.
- `repeats` still counts the boundaries with no fresh frame (the lock
  rule's 25/30 conversion allowance is unchanged); a blended repeat is no
  longer a frozen picture.
- Known costs to read on the box (review round 1): MAX's residency is per
  slot, so a blended boundary re-uploads the previous boundary's incoming
  picture into the outgoing slot (≈ 55 uploads/s instead of 25, on MAX and
  on the FHD Spout compositor); swapping the two slots' textures would save
  it if `upload_us_p99` shows it. `SP-program` paints a two-sided fade on
  most boundaries of such a song (a 1080p song loses its pass-through):
  read `health.timing.submit_us_max`. The picture now shows the content at
  the boundary instant instead of the newest frame (≈ T/2 behind the
  audio), so a 24/25 fps take of the A/V gate reads `av_ms` ≈ T/2 lower
  than before, and `av_frame_offset` (the shown frame's pts) overstates the
  picture lag by that much.
- Box check on a 25 fps song: `/api/v1/ndi/health` `source_fps 25`, MAX's
  `upload_us_p99` (two pictures per boundary now) and `send_late`, and the
  wall's one-refresh runs (`ops\wall_runs.py`) against a 30 fps song.

## A picture is due within the rounding of its time (#381)

- **The finding.** A picture's time is a whole ms: rounded down by
  `mf_reader.rs`, or to the nearest by a WebM (VP9) stream, which our remux
  to MP4 keeps (33, 67, 100). The first picture of a map lands exactly on a
  boundary (`land_origin_on_grid`), so later ones came out up to 1 ms after
  theirs and one in three waited a slot: 154, 155, 155, 157. At 30 and 60 fps
  66 of 101 seeks and 34 of 101 resumes did it, and every seek whose frames
  came some slots late could. 29.97 fps did it from 0:00 around each crossing
  of the grid (19 pictures passed over in 80 s), a 30 fps VP9 file all the
  time.
- **The rule** (`pacer_due.rs`, the one due test of `prepare` and `service`):
  once the map is landed a picture is due up to 1 ms before its time
  (`DueEdge::Rounded`). One that comes later than that turns the edge
  (`AtItsTime`: due at its own time) until one reaches its boundary. So the
  hysteresis is as wide as the rounding, and 29.97 / 59.94 fps cross the
  edge once. Each test reads the file's own time: nothing adds up over 2 h.
- **Unchanged:** the first picture of a map (the sound is anchored on its
  boundary, so no sample of a song moves) and a picture that is blended toward
  (`is_blended_gap`: 23.976, 24, 25 fps), which is already shown at 250/256
  or more when it misses its boundary by under 1 ms.
- **Known limit:** at 29.97 fps a seek whose frames come late can show one
  step of two pictures at once and a repeat half a second later (9 of 6 060
  late seeks in the review's model, 3 806 before). Anchoring on another
  picture would move the sound.
- **A/V:** `av_frame_offset` may now read down to −1 ms at 30, 50, 60, 29.97
  and 59.94 fps: a picture shown up to 1 ms before its time moves the
  readings by up to 1 ms. Telemetry only; nothing reads it back.
- **Rounding:** an item's first `pts_ns` is negative (up to a slot) and
  `pts_100ns` rounds it toward 0 on purpose: the next picture then lands at
  its boundary or under 100 ns before it, so it is never late.
- **The song's end:** #277's early end is measured in the file's time and does
  not move. The last picture may come one slot earlier where it was late
  before (VP9 at 30 and 60 fps, a drifting rate near a crossing); every sample
  still plays, the slot of silence after it goes.
- **Tests:** `pacer_tests_cadence.rs` (11 rates, both roundings, seek / start
  / resume / item / song change / lag re-anchor / 2 h / a varying rate). The
  sweeps take the positions a play tells apart (`edges`: each picture's time,
  1 ms either side, 33 ms before it; a census over every ms, on the code before
  and after #381, found every other position playing as one of them), a resume
  one picture per rounding of their times (at most 12), an item every third
  ms of a slot and its edges: the file runs in ~4 s, it took 24 s (358 CPU-s)
  over every ms. `SOUGHT_SOUND`, `SOUGHT_BLEND`, `FROM_ZERO` and
  `FROM_ZERO_SOUND` are sums recorded on the code before #381 (re-recorded on
  cb12d358's tree for the smaller sweep): never re-pin them to make a change
  pass; a new sample is recorded on that tree again.
- **Box check:** the wall gate's 30 fps clip after a seek and after a resume:
  `/api/v1/ndi/health` `pacing.repeats` and `dropped` +0.
