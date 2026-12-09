---
paths:
  - "crates/sp-server/src/screen_share/**"
  - "crates/sp-server/src/api/screen_share*.rs"
  - "crates/sp-core/src/screen_share*.rs"
  - "crates/sp-decoder/src/h264*.rs"
  - "crates/sp-decoder/tests/h264_mft.rs"
  - "sp-ui/screen_share.js"
  - "sp-ui/src/pages/share.rs"
  - "e2e/screen-share.spec.ts"
  - "e2e/share-gate*.ts"
  - "e2e/post-deploy-screen-share.spec.ts"
---

# The notebook screen share, program source `-3` "Zdieľanie NB" (#360)

Design: #360 comment 7487172530; the settled details: ROZHODNUTÉ 7562879215.

## Wire (`sp_core::screen_share`, mirrored by `sp-ui/screen_share.js`)

- `GET /api/v1/share/ws`, one sharer at a time (a second: close 4409
  "už zdieľa: <name>"; a bad first message / hello / frame: 4400; no hello
  in 10 s: 4400; nothing from the page for 15 s: 4408, so a notebook asleep
  frees the seat — only its text / binary messages count, never a proxy's
  ping). A page of another host is refused 403 before the upgrade
  (`origin_allowed`, Origin host = Host).
- First a TEXT hello `{type:"hello", name, video:{codec "avc1.*", width,
  height}, audio:{rate, channels 2}|null}`; then BINARY `[kind][ts µs i64
  LE][payload]`: 1 key AU, 2 delta AU (Annex B), 3 stereo s16 LE PCM, 4
  silence filled in, 5 silence taken back (u32 LE frames), 6 a piece of the
  next AU (its last piece comes under its own kind). TEXT after the
  hello: `{type:"audio", rate}` (a fresh buffer + sound stage, the picture
  stays), `{type:"beat"}` every 2 s. The server answers `ShareStatus` JSON
  every second.
- **A quiet capture** (`SoundTimeline`): a sound track is always announced;
  with no sound for 200 ms over 4 beats the page fills silence in real
  time. Sound whose stamp continues the sound before the fill was LATE: the
  unplayed fill is taken back (`Playout::take_back`), a part already played
  counts as an underrun. Inside running sound only a 100 ms stamp hole is
  filled (stamps jitter). Whether real captures go quiet, and whether their
  stamps count the quiet, is not measured; if they do not, a pause under
  1 s reads as late sound: its fill goes back and the buffer can run out.
- **The beats come from a Worker**: the sharing tab is in the background,
  where a page's own timers are throttled. The spec replaces the page's
  `setTimeout` / `setInterval` with no-ops to prove it.
- **Both kinds' stamps are put on the page's `performance.now()` clock**
  (`ClockMap`, the min of arrival − stamp over 10 s): branded Chrome stamps a
  capture's AudioData from its own start and its VideoFrames on the system
  clock (measured: 337 599 µs vs 1.58e12 µs), so raw stamps cannot be
  compared.
- Chrome's fake audio device runs 44.1 kHz OR 48 kHz (seen both on one box):
  never assume 48 kHz; the stage converts from the hello's rate.

## Sound (`screen_share/audio_stage.rs`, sim: `audio_stage_sim_tests.rs`)

- dstack's `Converter::drifting(rate, 48000, 2, 1600, Fixed::Output)`, its
  ppm from dstack's `Controller` (Basis::Arrival) on the playout depth.
  **Ask `input_frames_next()` AFTER `set_ppm`**: the ratio change moves it,
  and a block made with the old count came out short (a zero tail, a step in
  the waveform at 0 ppm in the sim).
- The notebook is the PRODUCER: the rate point is mirrored (`now + lag`,
  lag = now − produced), and the lag is an EMA (20 s) used only after 40 s
  (`LagFilter`): the raw lag saws by a chunk and jitters with TCP, so the fit
  never locked (every window a "stall"), and the EMA's own start-up slope
  locked the fit at +960 ppm before the warm-up existed.
- The controller holds a fixed BASE target; a grown target is an offset on
  the depth it is fed (`DEPTH_FLOOR_S` −10 s: the offset depth goes below 0).
  Calm zone 25 ms (network jitter in a window mean).
- **Order at a start / resume / skip: `reset`, then `set_ppm`, then
  `input_frames_next`.** A reset after the count was read left 33 ms of
  zeros and a full-level start, a pop after most underruns; the tests that
  only checked `samples[0] == 0` passed on it. A test of a fade checks the
  level it reaches and the largest step (`check_ramps`).
- A start / resume / last-resort skip: `Converter::reset` + a fade on the
  INPUT block (a fade on the output still carries the jump through the
  sinc's history). A backlog over the target found when play (re)starts is
  dropped there, inside the gap. One-block delay line = the fade-out of an
  underrun's last block.

## Picture (`video.rs`, `decode.rs`, `sp-decoder/src/h264*.rs`)

- AUs queued encoded (≤ 300, then dropped until a key unit), decoded ≤ 4
  ahead on `share-decode` (a new decoder per session), placed against the
  sound leaving now (its first frame's stamp minus the converter's delay);
  while no sound leaves (none shared, buffering, none delivered): the
  arrival clock (min offset of two 5 s windows) − the target.
- MF's H.264 MFT pads the surface to whole macroblocks: cut the visible
  picture by `MF_MT_MINIMUM_DISPLAY_APERTURE` (`visible_nv12`,
  `aperture_size`), re-negotiate on `MF_E_TRANSFORM_STREAM_CHANGE`.
  `tests/h264_mft.rs` decodes `fixtures/share_64x50.h264`
  on the Windows job (50 rows, padded to 64; compared byte for byte with
  ffmpeg's decode, one picture per unit). Cross-check Windows code from Linux:
  `cargo check -p sp-server --tests --target x86_64-pc-windows-gnu` with
  `CXX_x86_64_pc_windows_gnu` / `AR_…` pointed at stub scripts (sp-gpu's
  build.rs compiles Spout C++; for a check only the outputs must exist).

## Program

- Cut to `-3` only while a sharer is connected (404), never restored at
  start, no wall owner (`program_on_air::wall_owner`), not counted as a
  playlist on air in the usage summary, ledger path `input:share`
  (underrun, hard_recentre, overflow, resync; gated in on program with a
  sharer). The facade's press of "Zdieľanie NB" is the share, never cg OBS.
- One buffer per session and rate (`epoch`), one picture queue per session
  (`generation`): a stale picture's later stamp froze the next session.
- Off program the input still steps the sound and places pictures
  (`shown`), so a cut is in step at once.
- **The post-deploy gate never cuts to `-3`**: SP-program feeds the wall
  and FOH, and the fake capture's tone must not reach the hall. It proves
  the path through `shown` / `pictures` / `underruns` over 60 s.

## UI

- **The sound shares one socket with the pictures**: a 1080p screen of text
  gives key frames of 450-780 kB at ANY bitrate (measured, Chrome 157), so
  a picture goes out in 8 kB pieces (kind 6) while < 48 kB wait in the
  socket, the sound between them (`VideoOutbox`). `SendPolicy` holds a
  picture back BEFORE it is encoded while one waits > 150 ms, and judges the
  bitrate over 2 s of ordinary pictures, never by a key frame (every new
  bitrate starts with one). The server's `buffer_ms` under half its target =
  a queue the page cannot see. No periodic key frame (it stopped a text
  screen for a third of a second at 10 Mb/s): only at the start, for a new
  size or bitrate, and when `video_dropped` + `decode_errors` grew.
- A sound `MediaStreamTrackProcessor` needs `maxBufferSize` (Chrome keeps
  100 ms and drops the rest of a page stall); a changed surface size needs
  `configure` (else a stretched picture); the kept last picture is sent
  again every second from the beats (a still surface gives no next one).
- `/zdielat` (`pages/share.rs`, no tab), linked from the Program control
  (`program-share-link`); the source button `data-playlist-id="-3"` shows
  while `share.connected`.
- Chrome flags for a spec: `--use-fake-ui-for-media-stream
  --use-fake-device-for-media-stream
  --auto-select-desktop-capture-source=Entire screen` (bundled Chromium
  encodes H.264 too); mock knobs `/__mock/share-stats`, `/__mock/share-reset`.
  `share-timeline.spec.ts` runs `SoundTimeline` / `ClockMap` in node.
- Two guards of one lock in ONE expression deadlock
  (`(s.playout().frames(), s.playout().rate())`): one statement each.
