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
  - "scripts/uxplay/**"
  - ".github/workflows/uxplay-build.yml"
  - "sp-ui/src/components/share_airplay.rs"
  - "e2e/*airplay*.ts"
  - "e2e/*rtsp*.ts"
---

# The notebook screen share, program source `-3` "Zdieľanie NB" (#360)

Design: #360 comment 7487172530; the settled details: ROZHODNUTÉ 7562879215.

## Wire (`sp_core::screen_share`, mirrored by `sp-ui/screen_share.js`)

- `GET /api/v1/share/ws`, one sharer at a time (a second: close 4409
  "už zdieľa: <name>"; a bad first message / hello / frame: 4400; no hello
  in 10 s: 4400; nothing from the page for 15 s: 4408, so a notebook asleep
  frees the seat — only its text / binary messages count, never a proxy's
  ping). After its close frame the server reads on until the page closed
  (≤ 2 s): a socket dropped with messages unread is reset, and on Windows the
  reset took the code and the reason with it. A page of another host is refused 403 before the upgrade
  (`origin_allowed`, Origin host = Host).
- First a TEXT hello `{type:"hello", name, video:{codec "avc1.*", width,
  height}, audio:{rate, channels 2}|null}`; then BINARY `[kind][ts µs i64
  LE][payload]`: 1 key AU, 2 delta AU (Annex B), 3 stereo s16 LE PCM, 4
  silence filled in, 5 silence taken back (u32 LE frames), 6 a piece of the
  next AU (its last piece comes under its own kind). TEXT after the
  hello: `{type:"audio", rate}` (a fresh buffer + sound stage, the picture
  stays), `{type:"sound_break"}`, `{type:"beat"}` every 2 s. The server answers `ShareStatus` JSON
  every second.
- **A quiet capture** (`SoundTimeline`): a sound track is always announced;
  with no sound for 200 ms over 4 beats the page fills silence in real
  time. Sound whose stamp continues the sound before the fill was LATE: the
  unplayed fill is taken back (`Playout::take_back`), a part already played
  counts as an underrun. Inside running sound only a 100 ms stamp hole is
  filled (stamps jitter). Measured on a real TAB capture (Chrome 157, Linux):
  a silent tab delivers 100 chunks a second, stamps and all, also across a
  pause, and "Share this tab instead" goes on in the same stamps. A window /
  whole-screen capture, Windows and macOS are not measured; if one goes quiet
  and its stamps do not count it, a pause under 1 s reads as late sound: its
  fill goes back and the buffer can run out.
- A beat's fill after a page stall is at most 1 s, and it ENDS at the page's
  clock (`fillQuiet`): the server places pictures by these stamps. Stamps
  that go back over 100 ms started over: `ClockMap` forgets its window.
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
- **A delivery stall never enters the mean** (#360, the owner's share read
  −1500 ppm for a notebook at −69 and sat at the −300 clamp until the buffer
  ran dry): a lag more than `STALL_GATE_S` (0.5 s) over the arrival envelope
  (`video::ArrivalClock`, the least lag of the last one or two 5 s windows)
  HOLDS the mean, its clock moving on. Fed a stall, the EMA rose within a
  window or two (dstack's `RateFit` re-bases that away, > 10 ms) and fell
  back over the time constant (kept as a slope): every stall read the
  notebook FAST, and a re-based fit realigns onto its own line for its
  600 s. Bursty delivery alone (sound sent with 8–27 fps pictures) never
  moved it. Never fit the envelope itself: it moves in whole 33 ms / 10 ms
  steps the fit re-bases away with the drift in them. A LASTING step (a page
  frozen past its 1 s fill): once the envelope moved too, a lag more than
  the gate from the mean moves the mean by the envelope's step (a level the
  fit re-bases or flushes), never by a ramp (+186 ppm) nor to the one lag
  (+491 ppm: the lag sits anywhere in its saw). The sim's arrival (the sound
  waits for the next picture) is a worst case: the page sends sound between
  the pictures' 8 kB pieces. Gate pinned by
  `audio_stage_rate_tests.rs` (10 min, stalls a minute, rate ≤ 15 ppm after
  300 s and ≤ 5 at the end) and the scratch model in #360
  issuecomment-7627002471. Read live: `share.sound_frames` against
  `health.last_stamp_100ns` (both on `GET /api/v1/program`) is the true
  arrival rate to compare `rate_ppm` with (mirrored: −rate).
- The controller holds a fixed BASE target; a grown target is an offset on
  the depth it is fed (`DEPTH_FLOOR_S` −10 s: the offset depth goes below 0).
  Calm zone 25 ms (network jitter in a window mean).
- A stall grows the target to the WHOLE stall (the target that ran out +
  the gap after it) × `STALL_HEADROOM` 1.5, capped at 1.5 s (#360,
  `grown_target`). Growing by the gap alone made the target equal the stall,
  so the next stall of that length gapped again (live 11.12.2026).
- **A share through the Cloudflare tunnel starts at the deepest target**
  (#360, live 14.12.2026): the public path (`sp.newlevel.media`) stalled
  about 0.6 and 0.9 s within a minute and gapped three times at 400 ms
  (400 → 850 → 1375 ms), the direct path 0 in the same minute from the same
  browser; upload throughput through the tunnel 15–37 Mb/s, so jitter, not
  bandwidth. A socket with `cf-ray` (`api::screen_share::share_path`) is a
  `SharePath::Tunnel` session: `AudioStage::start_on` starts and floors it at
  `MAX_TARGET_S` (the picture follows the sound leaving: latency only);
  `share.tunnel` on the status. Live checks of the public path: only
  `sp.newlevel.media` takes SNV's Access service token (the box's secret
  store, used through `airuleset.py secret exec`, keys `*client_id*` /
  `*client_secret*`; `spsnv` refuses it), and Cloudflare 403s Python's
  default User-Agent.
- **A share is a tunnel share until the node serves its own https** (#360
  release review, #404): a browser offers `getDisplayMedia` only in a secure
  context, and the hall's plain addresses (`http://10.77.9.21:8920`,
  `sp.local`) are none. With `web_tls_name` empty a notebook shares through the
  tunnel (`https://spsnv…` / `sp.newlevel.media`) at the 1.5 s target, and the
  400 ms LAN target is only the post-deploy gate's own localhost. With the name
  set and the LAN's DNS leading it to the box (`web-tls.md`) the same
  `https://spsnv…` comes straight in on :443, carries no `cf-ray` and so is a
  LAN share at 400 ms. The page on plain http names that address (`web_tls.name`
  on the status) with a link, testid `share-https-link`. The
  page's `SendPolicy.status` reads "low" under half the target but never
  above `LOW_MS` 200 ms (a stall the deep buffer rode out is no slow link),
  and a sound-less share waits its path's delay (`ShareInput.path_delay_s`).
- **Order at a start / resume / skip: `reset`, then `set_ppm`, then
  `input_frames_next`.** A reset after the count was read left 33 ms of
  zeros and a full-level start, a pop after most underruns; the tests that
  only checked `samples[0] == 0` passed on it. A test of a fade checks the
  level it reaches and the largest step (`check_ramps`).
- A start / resume / last-resort skip: `Converter::reset` + a fade on the
  INPUT block (a fade on the output still carries the jump through the
  sinc's history). A backlog over the target found when play (re)starts is
  dropped there, inside the gap. One-block delay line = the fade-out of an
  underrun's last block. A full buffer's drop (4 s) needs no fade of its own:
  it leaves the depth over the last-resort limit, so the next block is a skip.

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
  sharer). A cut to -3 is the share, never cg OBS.
- One buffer per session and rate (`epoch`), one picture queue per session
  (`generation`): a stale picture's later stamp froze the next session.
- Off program the input still steps the sound and places pictures
  (`shown`), so a cut is in step at once.
- **The post-deploy gate never cuts to `-3`**: SP-program feeds the wall
  and FOH, and nothing of the gate may reach the hall. A sharer who left
  leaves the program on `-3`, and the next one is on program at once, so the
  gate refuses to start on `-3`, reads the source every 100 ms and closes its
  page the moment it is `-3`, not read within 1 s, or its measurement fails,
  the watch standing until the page is closed (`offProgram`), and its
  capture's samples are read as 0 (`silenceCapture`). It proves the path
  through `shown` / `pictures` / `underruns` over 60 s.
- Text a client sent goes into a log line, a name or a close reason only
  through `one_line` (bounded, no line breaks), a close reason through
  `close_reason` (123 bytes, cut between two characters).

## UI

- **The sound shares one socket with the pictures**: a 1080p screen of text
  gives key frames of 450-780 kB at ANY bitrate (measured, Chrome 157), so
  a picture goes out in 8 kB pieces (kind 6) while < 48 kB wait in the
  socket, the sound between them (`VideoOutbox`). `SendPolicy` holds a
  picture back BEFORE it is encoded while one waits > 150 ms, and judges the
  bitrate over 2 s of ordinary pictures, never by a key frame (every new
  bitrate starts with one). The server's `buffer_ms` under half its target
  AND falling by a fifth of it (or with pictures waiting here) = a queue the
  page cannot see; a depth that only stands low is an old trouble's mark (the
  servo refills 0.3 ms/s), and reacting to it held 15 fps for minutes. No
  periodic key frame (it stopped a text screen for a third of a second at
  10 Mb/s): only at the start, for a new size or bitrate, and when the status
  says `needs_key` while `keys_done` (key units decoded, refused or dropped)
  has caught up with the key frames sent. A state, not a growing count: the
  units in flight behind a refusal asked for a second key frame. The encoder
  may drop a key frame too: a later delta out of it asks again. A key unit
  after a refusal gets a new decoder (`decode.rs`).
- A link under the sound's own 1.5 Mb/s: over 3 s of SOUND in the socket
  (`SocketQueue` knows which of the last `bufferedAmount` bytes are sound) the
  page breaks the sound off (`soundBreak`, ≥ 250 ms, until 250 ms are left);
  to `SoundTimeline` that is a quiet capture, so silence with faded edges
  stands there and the delay stays bounded. The limit lies over the deepest
  the server's buffer stands (`MAX_TARGET_S` + `HARD_EXCESS_S` = 2.5 s) and
  under what it holds (4 s), tied by `the_pages_sound_limit_fits_the_buffer`:
  at 1 s it cut sound a grown buffer would have played. Each break is a
  `sound_break`: a WARN, `sound_breaks`, a ledger `underrun`, 0 in the gate —
  at most one per 250 ms per session (`SOUND_BREAK_GAP_US`, the page's own
  break is never shorter); the rest only count `sound_breaks_suppressed`.
- `SocketQueue` is settled at every send, and a text counts its UTF-8 bytes
  (as `bufferedAmount` does). A dropped key frame is asked again also when
  the stamps went back over `RESTART_MS` (the capture started over).
- A share with NO sound sends each picture whole: nothing drains the 48 kB
  window between two 50 ms beats, which held it to about 9 Mb/s. The age of
  its pictures is then read from the `SocketQueue`.
- A sound `MediaStreamTrackProcessor` needs `maxBufferSize` (Chrome keeps
  100 ms and drops the rest of a page stall); a changed surface size needs
  `configure` (else a stretched picture); the kept last picture is sent
  again every second from the beats (a still surface gives no next one).
- `/zdielat` (`pages/share.rs`, no tab), linked from the Program page
  (`program-share-link`); the source button `data-playlist-id="-3"` shows
  while `share.connected`.
- **Sound (owner trial 10.12.2026, line 1; ROZHODNUTÉ: whole screen, a
  jack, no virtual cable, no helper):** `getDisplayMedia` asks
  `suppressLocalAudioPlayback: true` (a TAB's sound stops playing on the
  notebook, the capture keeps full level); a window / whole screen is
  Windows' system mix, which plays locally whatever the page asks — the page
  says so (`share-sound-note`, `sp_core::screen_share::SOUND_NOTE_SK`: a
  jack in the headphone output, the notebook at 100 %). Whether the
  notebook's volume slider changes the shared level is NOT measured yet.
- **One tab (owner trial, line 2):** `/zdielat` reads the app's one program state
  and cuts through its ONE cut button (`components::program`, #379:
  `Program`, `CutButton`, `source_name`; a refusal reads under the program
  bar). `share-cut-on`
  only while THIS page's share is connected and -3 is not on program;
  `share-cut-back` while -3 is on program (also after a stop) to the last
  other source the page SAW on program (`remember_back`), else Blank -2
  (`cut_back_target`), its id in `data-playlist-id`. Never an auto-cut at a stop.
  Spec: `screen-share.spec.ts` "trial #2" tests.
- Chrome flags for a spec: `--use-fake-ui-for-media-stream
  --use-fake-device-for-media-stream
  --auto-select-desktop-capture-source=Entire screen` (bundled Chromium
  encodes H.264 too; the fake picture runs 20 fps unless the device flag says
  `=fps=30`, which the gate does); mock knobs `/__mock/share-stats`, `/__mock/share-reset`.
  `share-timeline.spec.ts` runs `SoundTimeline` / `ClockMap` in node.
- A live share from dev1 against a box (no secure context over plain
  http): `launchPersistentContext` (the insecure-origin flag needs a profile)
  with `channel: "chrome"` (Playwright's headless shell has no
  `getDisplayMedia` / `MediaStreamTrackProcessor`, so `share-start` stays
  disabled) and `--unsafely-treat-insecure-origin-as-secure=http://<box>:8920`
  next to the fake flags. A page stall = a busy loop in `page.evaluate`
  (#360 comment 7707384060).
- Two guards of one lock in ONE expression deadlock
  (`(s.playout().frames(), s.playout().rate())`): one statement each.

## An iPhone / iPad over AirPlay, a second sharer of `-3` (#364)

Design: #364 comments (the receiver table, then 16.12.2026 "how UxPlay
reaches the PC"). ONE share source: the phone is a SHARER of `-3` through
the same `ShareShared` (claim, playout, drift stage, decoder, grid input),
never a source of its own; one sharer at a time (a notebook sharing refuses
the phone, asked again every 2 s, and the other way round).

- **UxPlay** (GPL-3.0, upstream FDH2/UxPlay pinned by commit, PATCHED:
  below) runs as SongPlayer's CHILD (`screen_share/airplay/child.rs` pure +
  `child_win.rs` glue): `-n <name> -nh -pin <PIN> -p -vrtp
  "config-interval=1 timestamp-offset=0 perfect-rtptime=false ! udpsink
  host=127.0.0.1 port=5600 sync=false" -artp "pt=96 timestamp-offset=0
  perfect-rtptime=false ! udpsink host=127.0.0.1 port=5602 sync=false"`
  (`uxplay_args`; `build-bundle.sh`'s check and `smoke.ps1` use the same
  pipelines, pinned alike by `the_bundle_scripts_forward_with_the_same_pipelines`),
  no window, in a kill-on-close Job
  (`audio_host::client_win::kill_with_songplayer`), stdout / stderr re-logged
  under the target `uxplay`, restarted with the ASIO host's backoff,
  stopped and started again when the switch, name or PIN change
  (`Supervisor::step`, tested over a fake `Launcher`). A stop for changed
  settings only kills (nothing waits on the async loop): the killed child is
  kept (`stopping`) and the next one starts once its `exited()` says so — at
  most `STOP_WAIT` (5 s), then it is killed again and left — so the new
  UxPlay never meets the old one on TCP 7000 / mDNS; meanwhile, and on
  again inside any wait, the state reads `waiting`, never `off`. Settings
  changed while a failed start waits end that backoff at once (`tried`).
- **Its own mDNS** (UxPlay ≥ 1.74, no Bonjour): on Windows it joins and
  sends on ONE adapter, the first up one WITH a gateway
  (`lib/mdnsd/mdnsd.c::mdns_get_default_ipv4`), so never the Dante leg
  (no gateway by dstack's standard). Its listeners bind all addresses, on
  fixed ports (`-p`).
- **UxPlay's RTP mode drops the phone's times** (#364 round 8, measured on
  90adc43 + GStreamer 1.24): the video renderer leaves `sync` false in its
  RTP branch, so no PTS is set and `rtph264pay` repeats ONE random stamp on
  every packet; the sound's RTP time is `avdec_aac`'s own sample counter
  from 0 (no phone clock, no gap for a lost frame); nothing paces either
  stream. So the bundle is built with `scripts/uxplay/patches/0001-rtp-mode-phone-clock-pts.patch`
  (applied after the checkout; one that does not apply fails the build): in
  RTP mode video `sync = true`, audio `vsync = async = TRUE` (and LPCM's
  case 3, `sync = audio_rtp`, though UxPlay builds only ELD + ALAC,
  `NFORMATS` 2), both RTP pipelines `start_time` NONE + `base_time` 0
  before they play (so PTS = `ntp_time` = phone NTP + UxPlay's ONE
  `remote_clock_offset`, for good). `-ca` (cover art) would build a JPEG
  renderer whose branch resets the video's file-static `sync`: never pass
  it (the patch says so). No sound frame reaches the renderer before the
  phone's sync: `raop_rtp.c` dequeues nothing before `initial_sync`, and
  for AAC-ELD sets that from an ESTIMATE (`video_arrival_offset` +
  `DELAY_AAC`, `raop_rtp.c:611-619`) that the first real sync packet then
  corrects — a step of the sound's stamps the feed's overlap / hole rule
  absorbs (round 9 dropped round 8's `ntp_time_remote == 0` hunk: dead,
  0 only for a negative mapping). With the payloaders' `timestamp-offset=0
  perfect-rtptime=false` both RTP times are that clock × rate mod 2^32.
  Proven with no phone at every build: `scripts/uxplay/rtp_pts_check.c`
  links the PATCHED `renderers/video_renderer.c` + `audio_renderer.c`
  (its own logger, no `lib/`), feeds H.264 units
  (`rtp_pts_check.h264`) and uncompressed ALAC frames it makes (ct 2: no
  AAC-ELD encoder exists for a test; ELD runs the same pipeline after its
  own decoder) with phone times, and requires every picture's exact
  90 kHz time, the sound's exact 44.1 kHz time running on by its frames
  and a lost frame as a gap (unpatched it fails: "RTP time 0" on every
  packet). Build it on Linux against GStreamer 1.24 headers fetched with
  `apt-get download libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev
  libglib2.0-dev` + `dpkg-deb -x` (no root). The smoke checks the
  `songplayer-0001` markers in uxplay.exe and, in
  `licenses/uxplay-patches/`, the patch and `build-bundle.sh` (the GPL
  source offer, named in `COMPONENTS.txt`); a published release is tagged
  at the commit that built it (`gh release create --target github.sha`).
  Not covered without a phone: UxPlay's own `video_process` /
  `audio_process` (the shared offset, the AAC-ELD path and the estimated
  sound timing before the phone's first sync packet).
- **The bundle** is NOT in the installer: `.github/workflows/uxplay-build.yml`
  builds it in MSYS2 UCRT64 (`scripts/uxplay/build-bundle.sh`: uxplay.exe,
  its DLL closure from the prefix only, only the GStreamer plugins its
  pipelines name — UxPlay refuses to start without app / libav / playback /
  autodetect / videoparsersbad; `videoscale` is `videoconvertscale` since
  1.22 — licences + `COMPONENTS.txt`), checks it on a clean PATH, and a
  dispatched run with `publish` releases the zip; SongPlayer downloads it at
  the first switch-on into `<tools>/uxplay/<sha16>/`, sha256-pinned
  (`airplay/bundle.rs` `BUNDLE_TAG` / `BUNDLE_SHA256`, entries checked with
  `enclosed_name`, a `.complete` marker last). A new build = those two
  constants. UxPlay's own CMake adds `-march=native`, so the build passes
  `-DNO_MARCH_NATIVE=ON` and `check_baseline.sh` refuses any AVX code in
  uxplay.exe: a build for the runner's CPU passed the smoke there and died
  on resolume-snv with 0xc000001d (22.12.2026). The child's GStreamer reads only the bundle
  (`uxplay_env`: its `bin` first on PATH, `GST_PLUGIN_SYSTEM_PATH`, the
  scanner, a registry in the tools dir).
- **The RTP side** (pure, Linux-tested): `rtp.rs` (header, CSRCs,
  extension, padding, sequence order), `h264_depay.rs` (RFC 6184
  mode 1 into Annex B units; a lost / malformed packet drops its whole
  unit, a loss at a unit boundary drops the next one too; a new SSRC or a
  sequence jump over `MAX_GAP` 1024 either way is a new stream, a packet
  ≤ `MAX_REORDER` 64 behind is stale; every dropped unit and every restart
  is a `Sink::gap` IN ORDER with the units, and the feed turns it into
  `ShareShared::video_gap` → `VideoQueue::gap`: the deltas after it wait
  for a key unit, never decoded against a picture that never came;
  `video_gap` and `push_video` compare the QUEUE's own generation under its
  lock — a session check under the session lock alone let a released
  session's late call into the next session's queue; the depacketizer's
  counts run on across sessions, `new_session` forgets only the stream),
  `feed.rs` (the session: the first packet claims, 3 s quiet releases;
  STAMPS ON THE PHONE'S OWN CLOCK (ROZHODNUTÉ #364 round 8, after rounds
  2–8 each found a new lipsync gap in rules that inferred timing from
  packet ARRIVAL — settling windows, ahead / behind runs, per-stream
  anchors, SSRC re-anchoring: all DELETED, do not bring them back): in
  units of 1/4 410 000 s (lcm of 90 000 and 44 100: a video tick is 49
  units, a sound tick 100) both RTP times are the same clock mod 2^32
  units (973.9 s), so `SessionTimeline::stamp` unwraps each one to the
  value nearest the session's newest stamp (whatever their unrelated 32-bit
  numbers); ONE offset (local − phone) is set at the session's first packet
  from its arrival and arrival never moves it again; ONE rule: a stamp more
  than `RELAY_US` 1 s off its arrival, either way, in either stream,
  re-lays that offset on it for both (`relays`: UxPlay re-laying its own
  offset, a drift of a whole second) — judged only on a stamp at or past
  the session's NEWEST phone time (review round 9). An older stamp is
  LATE DATA (`Laid::Late`): a stalled stream's backlog arriving between
  the other stream's on-time packets keeps its own time, is dropped as late
  downstream and never re-lays (round 8 re-laid it on every alternation,
  22 times in 250 ms, fast-forwarding the backlog); only once nothing
  reached the newest time for over 1 s of arrivals (UxPlay laid its offset
  BACK) is an older stamp judged. Residual: a stall of BOTH streams over
  1 s re-lays on its first packet (it is the newest, and late) and again
  each time the backlog's stamps then stand over 1 s ahead (2 re-lays for
  1.2–1.5 s, 3 for 2.5 s), so the session may end up to 1 s later than it
  began (both streams, in step). A new SSRC restarts the depacketizer and
  forgets the sound's continuity, never the timeline. The SOUND: L16
  big-endian → f32. Its phone-NTP stamps step a tick or so against the
  frames (UxPlay re-anchors its sound clock at each sync packet,
  `raop_rtp.c:527` / `:706`; `rtpL16pay` truncates a split's time), so a
  hole or overlap under `JITTER_FRAMES` (240, half an AAC-ELD frame) runs
  on continuous — each +1 step was a one-frame fill, a dip about once a
  second (round 9) — and the next stamp is re-seated on the packet's OWN
  end, so a steady phone sound-clock vs NTP rate difference never adds up
  (round 10: without it ±20 ppm made a 240-frame fill or drop every
  ~272 s). Above it a hole is filled with silence of its exact length and an
  overlap dropped until the stamps are new again (the next frame's stamp
  never moves back: a sound stepped back 0.3 s drops all of it), the drop
  faded across its splice like a fill (`Playout::splice`: the buffered
  sound's last `EDGE_US` out, the next push in); a hole or overlap over 1 s
  is neither filled nor dropped (it only forgets the next frame's stamp), a
  re-lay forgets it too. EVERY discontinuous join fades the same way
  (round 11): a drop, a lost piece inside the jitter range (a hole of at
  least `SPLICE_MIN_FRAMES` 8 — the stamps' own 1–2-tick steps never fade,
  `a_one_tick_step_of_the_stamps_never_fades_the_sound`), a jump over 1 s, a
  re-lay and a new sound SSRC; a claimed session starts with none pending.
  A splice with under 5 ms buffered fades only what is left and does NOT
  set `ran_out` (dropped in round 11: forcing the stage's ~400 ms refill
  for it would be worse than the short edge). KNOWN LIMITS (review round 10, to measure with a
  real phone, #364's checklist): the rule that judges an older stamp after
  1 s of no newest time (UxPlay laying its offset back) loses ~1 s of
  sound and picture as late — its own case is a phone switching mirror →
  audio-only → mirror within 3 s; the lead between the streams is not
  measured (UxPlay's own display path puts AAC-ELD ~0.17–0.25 s ahead of
  the picture; here both carry the phone's own times, so any lead the
  phone stamps in stays); a lost localhost packet under 240 frames (an
  L16 packet is ~133–350 frames) is spliced by the jitter rule, not filled
  (the sound jumps that many frames, faded across); a
  still, silent screen sends nothing (first real iPhone, 26.12.2026), so 3 s of
  silence (`IDLE_END_US`) end a session only once UxPlay's output says the
  mirroring is over (`child.rs` `MirrorWatch`): a new session would wait for a
  key picture, which an iPhone sends only when its mirroring starts.A shared picture is
  always placed `Place::Fit` (`decode.rs`): MAX's own rule cut a phone held
  upright. Each unit stamped at its OWN RTP time, also one a later packet
  closed. Tests: `feed_scenario_tests.rs` drives the real shape (both
  streams' stamps from one phone clock far into the day) through a late
  first IDR with its backlog, one stream late at start, a stall of both /
  of one, one stream's backlog interleaved with the other (no re-lay, every
  picture on the one offset), drift, either clock's wrap, UxPlay's offset re-laid by more and
  by less than 1 s, new SSRCs and a release / re-claim — each must end
  with picture and sound ≤ 40 µs apart. The lip-sync this gives is
  MEASURED on the hall Wi-Fi with a real phone, never assumed.
- **Settings** (`sp_core::screen_share_airplay`): `airplay_enabled` (only
  `true` is on; OFF by default on every node), `airplay_name` (blank =
  "SongPlayer" + the node's name, "SongPlayer SNV", ≤ 40 printable, no `"` / `\`, not starting with `-`: UxPlay
  would read it as an option), `airplay_pin` (4 digits), all checked in
  the settings PATCH. A PATCH that sends the AirPlay switch or the PIN
  (a name-only PATCH makes none) and leaves AirPlay on with no PIN gets
  one made IN THE SAME WRITE (`api::settings::prepare`
  → `prepare_with`, the maker injected for tests, `pin_from` of random
  bytes in production); the receiver's task still makes one for a box
  switched on before that. A PATCH's writes are ONE SQLite transaction
  (`update_settings`, `set_setting` takes any `SqliteExecutor`): all or
  none, so the switch is never stored without the PIN made with it.
  `share.airplay` on `GET /api/v1/program`
  (`AirplayStatus`: state, reason, name, PIN, pid, starts / exits, packet /
  unit / loss / fill counts).
- **UI**: `/zdielat`'s AirPlay block (`components/share_airplay.rs`): the
  line how to cast (`status_line_sk`: Ovládacie centrum → Zrkadlenie
  obrazovky → name, PIN; a waiting receiver's English reason only in the
  tooltip), the switch, name and PIN saved by "Uložiť"; refusals in Slovak
  before anything is sent. A save sends ONLY the fields that differ from
  what the panel last read (`PanelValues::changes`, #229): a tab opened
  before another one saved never puts an old PIN back; nothing changed =
  nothing sent ("Nič sa nezmenilo — nie je čo uložiť."). The fields show
  the AirPlay keys AS STORED: read at the start and again after every
  successful save (the settings-section pattern; the save stays busy
  until that read-back lands — the switch, name and PIN are disabled
  meanwhile, so the read-back never overwrites a typed value — and one
  that fails reads "Uložené, ale
  nastavenia sa nenačítali — obnovte stránku." with saving off), so a
  blank PIN saved with AirPlay on comes back as the PIN the save made. The PIN field is NEVER filled from
  the polled status (ROZHODNUTÉ, #364 round 5: three review rounds of
  races — a late status, a slow PATCH, a blank right after a typed save —
  all came from that fill; `pin_to_fill` / `known_after_save` and the
  Effect are deleted, do not bring them back); only the status LINE shows
  the live PIN. Mock: `airplayRefusal` / `airplayBody` (`share.airplay`
  from the stored settings, PIN 4826 made when none), its PATCH makes
  4826 as the server does; `/__mock/airplay-casting {on}` moves the
  counters every read; `/__mock/settings-next-get {fail, delay_ms}` fails
  or holds the next settings GET (a read-back);
  spec `e2e/share-airplay.spec.ts`.
- **A real cast measures itself** (`phone/tally.rs`): guests bring the
  iPhones, nobody stands by. The box log gets `airplay: measured, a minute of
  the cast` every minute and `… the whole cast` at the end. `lead_ms` > 0 =
  the sound arrives later than the picture; the change of the `*_ahead_ms`
  means over the minutes = the phone's clock against the PC's; `sound_ppm` =
  its sound clock against its own stamps over the longest sound without a hole
  (`sound_run_s`: trust it from 10 minutes on); the losses count from the
  cast's start, `video_lost_packets` the pictures' only (lost sound = filled
  frames). A re-laid stamp ends the counting with its own line. An end and a
  new session right after may be the 3 s idle rule meeting a still, silent
  screen, a Wi-Fi hole or a guest who started again: ask what was on the phone.
- **Gate**: `e2e/post-deploy-airplay.spec.ts` (+ pure `airplay-gate.ts`):
  off passes (logged); on needs `running` with a pid that listens on TCP
  7000 (`Get-NetTCPConnection` on the runner's box), bounded 120 s,
  and its `_airplay._tcp` entry (`airplay-advert.ts`, multicast DNS asked from
  `lan_ip`) names the LAN address alone.

## An Android phone over RTSP, a third way onto `-3` (#364)

Design: #364 comment 25.12.2026. Android has no built-in cast a free server
can take (Miracast and Google Cast are closed), so the guest installs
ScreenStream (MIT; the store version has ads) and publishes to us: its mode
RTSP → Client. What it sends was read from its source, 4.5.5.

- **Shared with AirPlay** (`screen_share/phone/`): RTP, the H.264
  depacketizer, `Feed` and the tally. What differs is a `FeedKind`
  (`AIRPLAY`, `RTSP`): name, log tag, sound rate, idle end, the common clock's
  units. ScreenStream stamps both streams by one clock with no offset; other
  senders (ffmpeg) give each stream a random one, so a second stream that is
  over 30 s off is laid on its arrival once (`shift_for`).
- **The app loses sound silently**: when the Wi-Fi stands it throws sound frames
  away, and it stamps by counting packets, so later sound stamps are too old
  with no hole to see. `phone/lipsync.rs` compares the least delayed packet of
  both streams per 2 s window with the cast's best and moves the sound
  (`sound_moves`). Only what the sound itself shows counts: a still screen sends
  one late picture per slide, and that must never move healthy sound.
- **The server** (`screen_share/rtsp/`): port 8554 on the LAN address alone
  (`mdns::lan_ipv4_or`: never the Dante leg), open only while
  `airplay_enabled` is on: ONE switch and ONE PIN for all phones, the PIN being
  the password in the address. Only the AirPlay task makes a missing PIN.
  Basic only: offered Digest, the app would use that. Ten wrong PINs shut
  their address out for 60 s; a connection without the PIN is closed after 10 s.
- **TCP only.** The app in "Auto" offers UDP and TCP in one header and takes
  the TCP answer; "UDP" alone gets 461.
- **A still screen sends nothing**, so silence of a stream ends no session: the
  app's own sign of life (`Session: …;timeout=15` → every 10 s) keeps it, and
  20 s without a byte ends it.
- **libopus, not `opus-decoder`**: the pure-Rust one decodes music at only 1 to
  3 times real time.
- The guest's steps on `/zdielat` (`steps_sk`) quote the app's own English
  labels: check them against its `strings.xml` when the app changes.
- **Gate**: `e2e/post-deploy-rtsp.spec.ts`: ffmpeg casts 8 s to the shown
  address; every picture and sound packet must arrive. The share is not put
  on program. A real phone's numbers stand in the box log as `rtsp: measured`.
