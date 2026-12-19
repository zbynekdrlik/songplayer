---
paths:
  - "crates/sp-server/src/playback/program_bus*.rs"
  - "crates/sp-server/src/playback/program_on_air*.rs"
  - "crates/sp-server/src/playback/program_authority*.rs"
  - "crates/sp-server/src/playback/runtime_pipeline.rs"
  - "crates/sp-server/src/playback/engine_play.rs"
  - "crates/sp-server/src/api/routes_status.rs"
  - "sp-ui/src/components/player.rs"
  - "e2e/player-off-program.spec.ts"
  - "crates/sp-server/src/playback/scene_catalog*.rs"
  - "crates/sp-server/src/playback/ndi_health_expect*.rs"
  - "crates/sp-server/src/playback/program_output*.rs"
  - "crates/sp-server/src/playback/program_audio*.rs"
  - "crates/sp-server/src/playback/program_trace*.rs"
  - "crates/sp-server/src/playback/program_video_quiet*.rs"
  - "crates/sp-server/src/playback/handle_pipeline_event*.rs"
  - "crates/sp-server/src/playback/program_canvas*.rs"
  - "crates/sp-server/src/playback/program_uyva*.rs"
  - "crates/sp-server/src/playback/band_pool*.rs"
  - "crates/sp-server/src/playback/paced_output*.rs"
  - "crates/sp-server/src/api/program*.rs"
  - "sp-ui/src/components/program.rs"
  - "sp-ui/src/components/program_control.rs"
  - "e2e/program-control.spec.ts"
  - "crates/sp-core/src/program_refusal.rs"
  - "crates/sp-server/src/playback/ndi_feed*.rs"
  - "crates/sp-server/src/playback/picture*.rs"
---

# Program bus + NDI `SP-program` (#209, B1 of EPIC #174)

SongPlayer is the master switcher: its own NDI output `SP-program` carries the
playlist cut to it. Design record: #209 comment 5844972899. #221 lane 3:
`SP-program` is SongPlayer's ONLY NDI sender — a playlist pipeline has no NDI
output of its own and feeds this bus alone (`pipeline-testability.md`).

## How a boundary reaches the program

- The paced consumer (`paced_output.rs::PacedConsumer::submit`, the
  pipeline-lifetime consumer since #147) delivers each boundary job to its
  `BoundaryOut`; in production `InstalledBus` → `paced_output::offer_to_bus`
  (#221 lane 3; before, it sent the job to the playlist's own NDI sender
  first and offered an `Arc` copy, `program_copy`, deleted): the job is
  MOVED into `ProgramBus::offer(pid, job)` (it takes NO clock, see below)
  only when the source can own a program boundary, but EVERY paced source
  records its progress on every boundary (`ProgramBus::touch`, inside
  `offer_to_bus`). Without that, the source you cut to looks absent until
  its first owned frame lands, and a slow first frame (> the sender's b+1 ms
  check) turned the cut boundary black (#209 review finding). Tests:
  `paced_output_tests_bus.rs` (a playlist on program reaches the bus, one
  off program only touches it) and `program_bus_tests.rs`.
- #215: every offered pair carries `SubmitJob::live` — `true` only for the
  source's own decoded content (the pacer's `PacedSink::emit`, an NDI input
  capture), `false` for every standby pair (`emit_standby`, the
  `default_submit_shared` black / fill / held frame, `fill_job`, the input's
  standby). The cue gate (`program-transition.md`) opens a fade on the first
  live pair; ownership and forwarding ignore the flag.
- Both the playing path and the idle fill go through that ONE submit thread,
  so an idle source offers its own #147 standby pair and a cut to it carries
  that pair — no special case. Since #147 (design record 5845527884) the
  thread also services the boundaries BETWEEN two scopes (a song change, a
  decoder open, idle→play) with the held picture + silence, and offers those
  fills the same way: a cut source no longer black-fills the program at its
  song changes.
- The bus reaches the submit thread as a process-wide `OnceLock`
  (`program_bus::install`, done once in `PlaybackEngine::start_program`), NOT
  through `PlaybackPipeline::spawn` — `pipeline.rs` is at the 1000-line cap.
  Only ONE test in the whole sp-server test binary may call `install`
  (`the_installed_bus_is_the_first_one`); a second one would race it.

## Ownership, order, fill (all pure, `ProgramCore`)

- **One clock domain: the stamps.** The API's realtime clock and a submit
  thread's `WallClock` can both sit off the pacer walls after a UTC step: an
  unconfirmed step slews in at ≤ 1 ms per resample, and a step over 2 ms
  (the dantesync fleet date step) is followed in one event by each wall's
  step probe at its own next tick (#224; before, at each wall's second
  resample, #147). Since #224 part 2 a follow RELABELS (`genlock.md` "A date
  step relabels"): the whole slots move only the wire labels, every wall's
  timeline moves by the remainder r (< one slot), so for ≤ ~one boundary two
  walls sit at most r apart — inside the 3-slot fill grace for ANY step
  (`program_bus_tests_regrid.rs`: 0 fills / late drops / coalesces /
  resyncs with the program wall following a boundary before the source).
  The stamps the bus keys on are internal (timeline) boundaries; a reader
  without a wall uses `fleet_shift::timeline_now_100ns()`: the cut fallback
  in `persist_and_cut`, the scene-go-off re-check.
  So: a cut is placed from the newest stamp of the program's segment sources,
  the source cut to, or the program itself (`from`; the caller's clock only
  when nothing was seen); a boundary is declared missed BY TIME only in
  `release` on the `SP-program` sender's own long-lived wall, which it ticks
  ONCE PER GRID BOUNDARY (`program_output::BoundaryTicker`) — the pacer walls'
  cadence, so both slew a step in at the same rate (ticking per loop wake
  slewed 2x faster and black-filled the owner after a forward step — third
  review); `offer` reads no clock (it forwards and fills only a gap its owner
  is already past, `owner_passed`). Residual: a pipeline CREATED mid-slew
  anchors at the stepped time — after a backward step its stamps trail the
  program wall by the unslewed rest, so the grace fills its boundaries until
  the walls converge (rare: a step + a new playlist pipeline + a cut to it). Never pass a submit thread's clock into the bus again —
  the re-review showed it black-fills the owner's own boundaries after a
  forward step.
- Cut state = `(first_stamp, pid)` segments. A cut lands on
  `strict_next(strict_next(from))` = next boundary + `CUT_LEAD_SLOTS` (1).
  The previous owner keeps every stamp before it. A second cut on the same
  boundary REPLACES the first (the replaced source never owned anything); a
  cut back to the source that still owns that boundary just cancels the
  pending cut.
- #215: every cut ALSO opens a transition window (a crossfade of both
  sources over `n` boundaries, `ProgramJob::Mix`); a Cut is the zero-length
  window, i.e. exactly the rules above. The window, the mix, the deferred
  scene-go-off pause and the transition settings are in
  `program-transition.md`.
- A stamp-ordered reorder buffer releases strictly one boundary after the
  other: the new source's first frame waits for the old source's last one.
- A missing boundary is filled with the program's own standby pair: on the
  offer path only when its owner already touched/offered a LATER stamp (one
  source works in stamp order) or the reorder buffer overflows; on the
  sender's wall once it is reached AND (that | no owner | the owner is quiet
  > 1 s | 3 slots passed). More than 8 missed slots resync (like the pacer) —
  measured against the sender's wall, or the waiting frame on the offer path
  — never a black burst.
- An owned frame for an already-served boundary is `late_dropped`. A frame
  from a source that no longer owns anything is `NotOwner` (its segment is
  pruned once the cut boundary is served).
- Bounds: program queue 10 (a full 8-slot gap fill + the frame), reorder
  buffer 16 (over it the missing boundary is forced). `release` is bounded to
  64 steps per call, so a mutant can never spin into a 300 s timeout.

## The sender + startup order

- `program_output.rs::run_program_loop` (Windows thread `program-output`,
  `mutants::skip`) wakes 1 ms after every grid boundary (`next_check_wait`) to
  release missed boundaries, and submits every queued job at once.
- #210: `ProgramOutput::serve` hands each boundary's audio block to VBAN
  FIRST, then does the video side (#223: a source picture's canvas fit, a
  mixed boundary's picture, the NDI submit), for every job kind — by
  structure: `split` (the audio side, no
  video work) → `feed_outputs` → `submit_video` (`vban-out.md` "Data path"; pinned by
  `program_output_tests_order.rs` with a held NDI send). It returns the
  boundary's `BoundaryMarks`, which the loop records
  (`ProgramBus::record_timing` → `health.timing`, the rate-limited WARN of a
  VBAN hand-off after its block's first packet was due, over VBAN's send
  latency L, #210 part 2; `vban-out.md` "The program boundary's timing"). #289 step 2: in production the audio side
  (`split` → `limit` → `feed_outputs` = `program_audio::AudioSide::process`)
  runs on the `program-audio` thread, the sender holds each job (now one
  slot early) to its stamp and takes its limited block from the line
  (`audio-outputs.md` "step 2"). #403: `AudioSide::process` then applies NDI's own gain (`program_ndi_gain_db`, after the outputs took their copy) to the limited block, which both NDI paths send (`audio-outputs.md` "A gain per output").
  `ProgramOutput::submit` is only the tests' shorthand
  (`#[cfg(test)]`, no clock, returns the stamp). #279 P1b: the video side
  is `submit_ndi` — the canvas (`submit_video`), or, from the GPU
  readback, the delay line ("NDI from the GPU readback" below).
- #251 step 4: right before `submit_video`, `serve` waits while the
  boundary lies in the quiet window after the PRIMARY display's vblank
  (`program_video_quiet.rs`: `video_start`, `VideoQuiet`, `wait_out` on the
  output's `SendClock`, `SpinClock` in production, `NoWait` by default).
  Arena reads Spout ~8 ms after the vblank, and memory-bus load there makes
  it show its older buffer (a +6 ms burst: 15-50x the wall's jumps back,
  #251 comment 6206181014); the video side (the canvas fit / a 24/25 fps
  blend, the NDI submit, the SDK encode and cg OBS's decode after it) is
  such load. The window is `program_video_quiet_from_ms` / `_to_ms` (3 /
  10.5 ms, applied with MAX's phases, `from >= to` or `to` past a refresh =
  off); the grid is the one the `program-max` thread paced MAX on
  (`MaxOut::video.publish_grid` in `pace`), none fresh (MAX off, a dark
  output) = no wait. VBAN and MAX already have the boundary; an NDI pair's
  audio waits with its video, its timestamps unchanged. At most 7.5 ms of
  delay: cg OBS's SP receivers latch their shallow FIFO depth from the
  ARRIVAL lag (camera-box, p90 + 15 ms budget; a swing over ~8-10 ms would
  leave them a frame deeper). Telemetry `max.video_quiet {from_us, to_us,
  grid, waits, wait_us_max}`. Box check over a 45 min drift cycle: the
  wall's exact jumps back per offer band, and cg OBS's log `genlock-fifo
  audit '<its SP-program input>'` (`shallow_depth=`, `shallow_latches=`,
  `audio_slews=`, `late_holds=`, `underruns=`; a rise of `shallow_depth`
  goes to camera-box, their issue 1302). Tests:
  `program_video_quiet_tests.rs` (the order through a recording clock).
  #251 "step 5" (suspending a heavy CPU child in that window of every
  refresh) was measured with no effect (paced 339-468 vs continuous
  362-445 jumps back per 60 s) and REMOVED; the disturbance is SongPlayer's
  own GPU uploads (`gpu-max.md` "Uploads"). Do not bring it back.
- #223 S2: between `feed_outputs` and `submit_video`, `serve` offers the
  boundary to `SP-program-MAX` (`offer_max` → `program_max::MaxOut`, on
  `ProgramBus::max()`): the NATIVE picture of a forwarded pair, both native
  pictures + the weight of a fade, black for the standby, never the
  1920×1080 canvas. `Arc` bumps into a 2-deep coalescing queue; the
  `program-max` thread composes on the GPU and sends over Spout on its own
  time, so a stalled MAX never delays VBAN or the NDI submit
  (`program_output_tests_max.rs`). `start_program` calls
  `program_max::start_max` BEFORE it spawns the `SP-program` thread (the
  setting `program_max_enabled` is applied first), and the Windows thread
  builds its output `.with_max(bus.max().clone())`. Details, the telemetry
  (`max` on `GET /api/v1/program`) and the box gate: `gpu-max.md` "Runtime
  wiring".
- `start_program` runs in `lib.rs::start` AFTER the startup pipelines
  (`startup_pipelines.rs`). #221 lane 3: `SP-program` is the only NDI
  sender. #357: `start_program` starts the `ndi-runtime` supervisor
  (`playback/ndi_runtime_run.rs`), which waits (≤ 10 s, #196) until the
  previous span or instance released the sender port span
  (`startup_pipelines::wait_for_program_ports_blocking`, SP-program's own
  port 5961, #240) before it publishes a span; the `program-output` thread
  starts at once with no sender and makes it off its thread on each
  published span (`program_output_follow.rs`, `ndi-sender-open` /
  `ndi-sender-close`, a skipped NDI submit counted meanwhile): a restart or
  a re-init gives it the same port (the first one the NDI runtime hands
  out), the one DistroAV's receivers reconnect to by URL. With no NDI SDK
  the thread still serves every boundary (MAX, the trace) with no sender. (Its port moved
  once, at the 0.71.0-dev.16 deploy that retired the per-playlist senders,
  which used to take the ports before it: read its URL on a receiver after
  that deploy.)
- A dead program sender (no NDI SDK, sender creation failed) shows as
  `health.submitted` not rising and a stale `last_stamp_100ns` on
  `GET /api/v1/program`; the cause is in the log (`SP-program` lines).
- The selected source persists as setting `program_source` (written BEFORE
  the cut; a failed write cuts nothing) and is restored with
  `select_initial` (owns every boundary, `cut_boundary_100ns: null`).

## `SP-program` is ALWAYS 1920×1080 (#223)

The owner's rule (ROZHODNUTÉ 28.9.2026 on #223): `SP-program` is always
1920×1080. cg OBS, the Presenter, the stage displays and the stream never get
a 1440p or a 4K picture, and its size never changes at a cut, a fill or a
fade. Before, it carried the on-air source's own size (2560×1440, 2560×1080,
2560×1280, 2048×858, 1920×960 in one evening on the box). Design record:
#223 comment 5972302641 (this slice; the full design, `SP-program-MAX`
included, is comment 5872871751).

- **The canvas** (`playback/program_canvas.rs`, `Canvas`): the program's ONE
  picture layout, w×h NV12, stride w, w·h·3/2 bytes. Production builds the
  sender with `ProgramOutput::fhd(sender)`: `PROGRAM_STANDBY_W/H` =
  1920×1080, 3 110 400 B (the standby's own constant; the FHD tests use the
  same constructor). `ProgramOutput::new(sender, w, h)` takes any size: the
  unit tests use small canvases, so they stay fast.
- **Every picture** `ProgramOutput::submit_video` sends is a canvas picture
  (#279 P1b: from the GPU readback NDI sends the compositor's FHD target
  instead, still 1920×1080; "NDI from the GPU readback" below), #388 sent
  as UYVA ("Transparent bars on NDI" below):
  - a forwarded source pair's picture (a paced source's, the NDI input
    "OBS manuál"'s, a paced standby/fill pair's);
  - the program's standby black (the canvas black itself);
  - a fade's picture, in ONE pass from both sides (`Canvas::fade`, #223
    follow-up, design record 5973498519): each side as it is when it is a
    canvas picture, fitted into the canvas as it is read when it is not, the
    canvas black when it is missing, the incoming side blended over the
    outgoing one (`program-transition.md`, "The mix"). The mix is exactly the
    canvas's bytes.
- **Pass-through.** A picture with the canvas's size and stride and AT LEAST
  its bytes (a decoder buffer may carry slack; the buffer's OWN length
  counts, not what its layout claims) is a canvas picture as it is: no
  fit (`Canvas::fit` returns the SAME allocation). #388: NDI then gets it
  converted to UYVA, a copy. The paced idle black, the program standby
  and a 1920×1080 song decoded on a 1920 stride are all canvas pictures.
- **The fit.** Any other picture is fitted into the canvas: placed by
  `nv12_fit::aspect_fit` (aspect kept, centred on even offsets, bars Y 16 /
  UV 128; #267: `SP-program-MAX`, the wall's feed, fills its width instead,
  `gpu-max.md` — this canvas keeps the bars), scaled bilinear by the #215 fused kernel as a plain fit
  (`mix_nv12_into` with `Paint::Fit(Side::Fitted)`: ONE side, every byte the
  fitted picture's, nothing else read — #223 follow-up; before, it also
  read the 3.1 MB canvas black as an unused second side) — in the sender's
  `mix_bands` row bands on its band pool, into a `frame_pool` buffer.
  A larger picture is scaled down, a smaller one up (the 720p dabing songs),
  a 16:9 one fills the canvas; 2560×1080 sits on rows 134 to 943. A padded
  stride at 1920×1080 is a repack (a fit at scale 1 copies every visible
  byte). A buffer short of the canvas's bytes is not whole NV12: it is drawn
  as the canvas black, never read past its end.
- **#392 gap 3: an item's mode** (`SharedFrame::place`, a fade side's third
  element `FadeSide = (Layout, &[u8], Place)`): `FitPlan::placed(src, dst,
  place)` places by `Place::fill` (`Target` / `Fit` = `aspect_fit` above;
  `Fill` = `sp_core::fit::cover`, `Stretch` = `stretch`: the rectangle is
  the whole canvas, so `cover_of` / NDI's alpha read no bar). The crop is in
  the taps: each axis is a `Crop { crop, scaled }` and a tap is `tap(crop +
  d, scaled, src)` (chroma: both halved, even), the scaled size less what the
  2×2 cap took, so a whole picture's taps are exactly the old ones. A
  canvas-sized picture passes through whatever its mode (every mode is the
  whole picture there). Pins: `program_transition_tests_place.rs` (scratch
  model), `program_output_tests_fhd_place.rs` (fill / stretch on NDI: alpha
  255 throughout, the quadrants where the mode puts them).
- **Plans.** One `FitPlan` per source layout and mode; the canvas keeps the
  `FIT_PLANS_KEPT` = 2 used last (both sides of a fade fit every boundary and
  rebuild nothing) and logs ONE INFO line per new plan: `program output: a
  picture of a new size — fitted into the SP-program canvas` (`width`,
  `height`, `stride`, `canvas_width`, `canvas_height`, `place`, `plans_built`). The
  thread-start INFO line names the canvas (`width`, `height`, `mix_bands`,
  `mix_workers`).
- **Cost, on the box.** The fit is video-side work: `serve` = `split` →
  `feed_outputs` → `submit_video`, so VBAN gets the boundary's block before any
  fit. `submit_video` reads `submit_start` BEFORE the picture work, so
  `health.timing.submit_us` (`vban-out.md`) is the fit (or the fade's
  picture) + the NDI submit.
  - **Row bands from the first deploy.** The lane's dispatch said to reuse
    the kernel's row bands; the slice's design record named them as the
    first lever only AFTER a box measurement (main session to confirm). A
    single band is likely over budget: box run 3 measured a fitted 1440p
    fade picture at 13.2–20.0 ms on 6 bands (#215 comment 5860381820).
  - **What it costs.** One pass per picture on EVERY forwarded boundary of
    a source that is not 1920×1080 (most of the catalog is 1440p), and one
    pass per fade boundary whatever its sides. The bands run on the
    sender's persistent band pool (`band_pool.rs`, #223 follow-up): band 0
    on the `SP-program` thread, band i on `program-mix-<i>`, the K − 1 = 5
    workers started once with the output and joined when it is dropped —
    no thread start per picture. Before the follow-up each painted pass
    spawned K − 1 scoped threads (~150 thread starts a second with a 1440p
    song on program), a fade with a non-canvas incoming side took two
    passes, and a plain fit also read the canvas black. SpeedHQ now encodes
    FHD, not 1440p (44 % fewer pixels), which pays part of it back.
  - **Box check, a 1440p song on program, then a 1920×1080 one:**
    - the program's `submit_us_max` / `submit_over_5ms`;
    - the size a receiver gets: any NDI receiver of `SP-program` (NDI Studio
      Monitor on the box) reads 1920×1080 with a 1440p and with a 2560×1080
      song on program (the thread-start INFO line prints only the configured
      canvas; #223's planned plain-receiver probe, slice S2, automates it);
    - the collateral on the other threads (on Windows every thread start
      runs each loaded DLL's thread attach under the loader lock): the
      on-program source's paced `pipeline: loop-stats … submit_call_us_max`
      and its `ndi: genlock … late=` line, against the same reads before
      this deploy;
    - a 300 ms AND a 1 s fade between two 1440p songs, the regression case:
      a fade between two same-size non-FHD songs was one byte-for-byte
      blend before #223, two passes after it (10.7–30.7 ms per boundary,
      `submit_us_max` up to 86 ms in the E2E's fades, #223 comment
      5973492929), and is ONE pass on the band pool since the follow-up
      (design record 5973498519). Its acceptance: `max_picture_us` under
      ~12 000 for a 9-boundary fade, steady `submit_us_max` near the
      pre-#223 15 ms, and `health.filled` / `late_dropped` / `coalesced`
      (and `cue_timeouts`) +0 over the fades.
  - **Levers, in order**, if `submit_us_max` passes one slot (33 333) or the
    collateral moves: the first two are built (#223 follow-up: persistent
    band workers, a one-pass fade); next, one band for a plain fit if the
    band hand-off (K − 1 worker wakes per picture) ever dominates; then the
    output buffer's memset (`out.resize` in `mix_nv12_into`: one serial
    3.1 MB write on the `SP-program` thread before the bands start, ~0.3 ms
    at FHD, ~4× that on a 4K canvas) — the bands could initialise their own
    part instead (it needs `MaybeUninit` slices, i.e. `unsafe`).
- **Out of this slice** (later #223 slices, comment 5872871751; revision
  3, 5979609879): `SP-program-MAX` is a fixed 3840×2160 picture composed on
  the GPU and sent over Spout since S2 (`gpu-max.md` "Runtime wiring"); its
  `MaxSide` holder plumbing (S3), the source FHD stage, the zero-receiver
  gate, NDI MAX and downloads above 1440p are later slices.
- Tests: `program_output_tests_fhd.rs` (the production canvas: 2560×1440,
  1280×720 and 2560×1080 sources → 1920×1080 stride 1920, the quadrants
  scaled not cropped, the 21:9 bars; pass-through as the same allocation,
  with slack; a padded stride repacked, a short buffer drawn black; a fade
  between two sizes drawn in the canvas; a 1440p↔1440p fade, one plan, both
  sides scaled), `program_canvas_tests.rs` (the layout, the pass-through
  rule, the two kept plans, the fit at every band count reading its picture
  alone, `Canvas::fade`'s one-pass pins and its plan order),
  `band_pool_tests.rs` (the persistent workers: where each band runs, the
  waits, a panic, the shutdown), `program_output_tests.rs` (small
  canvases), and
  `ndi_input_tests_fhd.rs` (the input's 4×2 picture goes out 1920×1080). The
  wire picture's bytes are read through `FrameSubmitter::held_frame`, the
  async holdover the SDK still points at.

## A boundary's picture: CPU or a ring frame (#279 P2)

Every hop of the program path carries a `Picture` (`playback/picture.rs`):
`Cpu(SharedFrame)`, or `Gpu(GpuFrame)`, a decoded picture in a ring slot
(from #279 P3a; production is all CPU in P2). The bus only clones it and
forwards it, so a ring frame reaches MAX by `Arc` and MAX samples it in
place (`gpu-max.md`, "The picture ring"). `SP-program`'s canvas reads
bytes, so it takes a CPU picture only (`Picture::cpu_for`): a ring frame
there is drawn as the canvas black (a blend partner's side as black),
counted (`canvas_misses`) and WARNed at most once a minute with the
count, with the source's
own audio and stamps unchanged: never a panic, never a hole. The canvas
never gets a GPU path (NDI can take the compositor's readback since P1b,
with `program_ndi_source=gpu`, default `cpu`; P5 deletes the canvas), so
P3a must keep a ring frame off the canvas: whenever NDI sends the canvas
(`CpuWhy` `setting` / `no_readback` / `stale` / `settling`), a
GPU-decoded song would show black on NDI `SP-program` (#279 P3a
precondition). Tests:
`program_bus_tests.rs::a_ring_frame_crosses_the_bus_by_arc_and_the_canvas_shows_black`,
`program_output_tests_max.rs::a_ring_frame_goes_to_max_itself_and_the_canvas_counts_a_miss`.

## NDI from the GPU readback: the one-slot delay line (#279 P1b)

Design: #279 comment 6218637444; the whole mechanism (the compositor's
topology, the readback, the feed, the tests, the box gates) is in
`gpu-max.md`, "NDI `SP-program` from the GPU readback". What the program
side does (`program_output_ndi.rs`, an impl split of `ProgramOutput`;
`ndi_feed.rs`, pure):

- **The effective source, per boundary.** `submit_ndi` asks
  `ndi_source_for(setting, feed newest, b)`: the GPU while
  `program_ndi_source` = `gpu` AND the readback's newest picture KEPT (a
  late one never counts) is at
  most 30 grid slots (1 s) behind b, else the CPU canvas (`setting` /
  `no_readback` / `stale`). Without a `MaxOut` (the unit tests' outputs)
  it is always the canvas. A compositor that cannot run never freezes NDI.
  After an automatic fallback the way back is gated (`ReturnGate`,
  ROZHODNUTÉ 6232669201 item 3): each canvas boundary takes the boundary
  before's readback as the GPU would, and only 30 on time in a row bring
  NDI back (`CpuWhy::Settling` until then) — never a boundary-by-boundary
  flap. The setting's flip to `gpu` is a first entry: at once. Any switch
  to the GPU takes the boundary before's readback as the last picture,
  so a picture missing right after it repeats that boundary (the black
  only when the boundary before was not read back); every canvas boundary
  forgets it. The feed's pictures are let go by THIS side alone (review
  round 5): at every canvas boundary under the setting, after the held
  pair's flush took its picture. The `program-max` thread never clears
  the feed: it usually reads the setting's switch first, and its clear
  made the held pair repeat the picture before.
- **From the canvas**: `submit_video`, stamped b, exactly as before
  (#388: UYVA).
- **From the GPU**: the pair HELD at b − 1 goes out with `feed.take(b −
  1)` (its limited audio moved in, the standby silence for a standby
  pair, its stamps and its item frame), and b is held. NDI is one slot
  late, picture and audio together, the stamps unchanged: camera-box's
  receivers latch a constant arrival lag. A missing picture repeats the
  last one (`ndi.repeats`), the constant opaque UYVA black before any; a
  picture not whole UYVA for the canvas is never sent. VBAN and MAX still get b at
  b (`program_output_tests_order.rs`: VBAN before any NDI call).
- **A switch**: to the GPU, b is held and nothing goes to NDI (one missing
  frame). Back to the canvas NO audio block is lost (ROZHODNUTÉ 6232669201
  item 1): the held pair goes out first (its readback, else the last
  picture, else the black: a repeat), then b on the canvas — two submits,
  contiguous stamps. Logged once, rate-limited (a
  `stat_window::StateLog` of the source: a change held back is said after
  the window, as the source is then), counted (`ndi.switches`). An
  automatic fallback is a WARN with its reason, the way back to the GPU
  and the setting's switch an INFO (ROZHODNUTÉ 6233825414;
  `program_output_tests_ndi_switch.rs`).
- `health.timing.submit_us` is the NDI submit alone from the GPU (both
  submits at a switch to the canvas); the trace's `wire_100ns` names the
  stamp NDI got (b − 1's; b's own at a switch to the GPU, where nothing
  went out, and at a switch to the canvas, where b − 1 went out just
  before b; `TraceWriter::record_sent`).
- `GET /api/v1/program` → `ndi {setting, source, delay_slots, fourcc,
  repeats, readback_late, feed_coalesced, switches, readback_us_p99,
  uyvy_us_p99, discoverable, runtime}` (`api/program_tests_ndi.rs`; #388:
  `fourcc` is `UYVA` from both sources; #357: `runtime` = the
  `ndi-runtime` supervisor `{state, epoch, reinits, last_reason,
  last_gap_ms, start_failures, bound}`, `null` without the NDI SDK, also on
  `GET /api/v1/program/ndi-runtime`); the mock serves the shape with
  `source: "cpu"`.

### Transparent bars on NDI (#388)

The owner's ROZHODNUTÉ 15.12.2026 on #388: the letterbox / pillarbox bars
arrive TRANSPARENT on Spout (`gpu-max.md`, the compositor's alpha) AND on
NDI `SP-program`, always, no setting. Design: #388 comments 7708837424 +
7740697304. NV12 has no alpha form in NDI, so `SP-program` sends UYVA from
BOTH sources (`PixelFormat::Uyva`, stride `width · 2`): the NDI SDK's
4:2:2:4 ("Frame types"), the UYVY plane, then at `p_data + stride ·
height` the alpha plane, `stride / 2` = `width` bytes a row, full range,
not premultiplied — `width · height · 3` bytes, 6 220 800 at 1920×1080.

- **The alpha is coverage**, the compositor's rule: the composition's
  black weight (the standby, Blank, a fade's missing side: opaque) plus
  the weight of every picture that covers the pixel. `uyva::Cover`
  (`program_uyva.rs`, a child of `program_canvas`, pure) holds the black's
  Q8 weight and each side's rectangle + Q8 weight; `alpha8` =
  round(q · 255 / 256). It is built from the kernel's OWN sides
  (`program_transition::cover_of(dst, Paint)`, in `nv12_mix.rs`): a
  `Side::Same` covers the canvas, a `Side::Fitted` its `FitPlan::rect`
  (even offsets and sizes: a UYVY pair never straddles an edge), a
  `Side::Black` and a fitted side the fit cannot draw (not whole NV12:
  painted all black) add to the black's weight. `Canvas::fit_cover` /
  `fade_cover` ask it for the picture `fit` / `fade` just made.
  #388 review item 2 (ROZHODNUTÉ on #388): a side faded over black on the
  producer (a presentation item's fade, `SharedFrame::faded` / `gain_q8`)
  is that much black over the WHOLE canvas: `Cover::faded(gains)` moves
  each side's q·(256 − g)/256 to the black's weight
  (`program_output_canvas.rs`: the fit's picture, a blend's two, a mix's
  two), so its bars fade in opaque black with it and its picture stays
  opaque, the compositor's rule (`gpu-max.md`).
- **The colour is straight.** The fused kernel still paints the NV12
  premultiplied composite (its pins untouched); where 0 < α < 1 — a pixel
  only one side of a two-picture fade covers — `uyva::straight` divides it
  around its black: Y′ = 16 + (Y′ − 16) / α, C = 128 + (C − 128) / α,
  rounded half up, saturated. NDI tells a receiver that cannot use alpha
  to "multiply the image against black": that gives back today's picture.
  The GPU readback does the same in its shader (`gpu-max.md`). Review item
  8 (camera-box): at α 0 the colour is the black, Y 16 / C 128, whatever
  was painted (`straight` returns the centre; the shader multiplies by 0),
  so a receiver that drops the alpha (vdisplay, cg OBS at low latency)
  shows black bars. Pinned on the wire:
  `program_output_tests_fhd.rs::the_bars_on_ndi_stay_studio_black_in_the_uyvy_plane`.
- **The conversion** `uyva::nv12_to_uyva_into(canvas, nv12, cover, pool,
  out)`: each UYVY row takes its luma row and the NV12 chroma row `y / 2`
  (4:2:0 → 4:2:2), a pair's chroma divided by its left pixel's α, in the
  sender's band pool (band i: rows `h·i/K .. h·(i+1)/K` of both planes).
  A picture that is not whole NV12 for the canvas converts as the black;
  an odd last column is the black. Review item 4: the bands write `out`'s
  spare capacity (`MaybeUninit::write`, every byte of their rows) and the
  length is set once every band counted its rows done: no 6.2 MB memset
  per boundary; the band slots are a fixed array (`MAX_UYVA_BANDS` 16),
  each thread's row alphas a thread-local `Vec`: no allocation per
  boundary.
- **Where** (`program_output_canvas.rs`, an impl split of `ProgramOutput`,
  #388 moved the video side out of program_output.rs, at the cap):
  `submit_video` → `source_picture` / `paint_mix` (the canvas picture +
  its cover) → `uyva` (a `frame_pool` buffer) → `burn` (`burned_uyva`, its
  square opaque) → `send` (the ONE UYVA submit, the delay line's too).
  The standby is a cached opaque UYVA black (`ndi_feed::BlackUyva`, held in
  the delay line's `NdiLine::black`). `mix_picture` (tests) stays the NV12
  canvas picture.
- **Cost**: one banded byte shuffle per boundary (`width · height · 3`
  written) after the fit / fade, inside `health.timing.submit_us`; a
  canvas picture is no longer zero copy.
- **#407: the alpha's cost, measured with an in-memory switch.**
  `POST /api/v1/program/ndi-alpha {"on": bool}` → `{"ndi_alpha"}`
  (`ProgramItem::set_ndi_alpha`, next to the burn switch; never persisted,
  a restart sends UYVA: the owner's #388 rule holds). OFF sends the SAME
  UYVA buffer as `PixelFormat::Uyvy` (NDI reads the first plane, the alpha
  plane after it is never read), chosen ONCE per boundary for both NDI
  paths (`program_output_canvas::wire_format`, the one `send`).
  `GET /api/v1/program` carries `ndi_alpha`, and `ndi.fourcc` names the
  FourCC on the wire (`ndi_feed::wire_fourcc`). While OFF a pixel only one
  side of a two-size fade covers shows its straight colour undimmed: a
  measurement tool, never left off. Tests: `program_item_tests.rs`,
  `program_output_tests_burn.rs` (canvas), `program_output_tests_ndi.rs`
  (the readback, no copy), `api/program_tests_ndi.rs`.
- **Consumers**: cg OBS (camera-box: genlock, the A/V gate's probe, the
  burn decoder), the Presenter and PP read `SP-program` over NDI: the
  format change is camera-box's contract (heads-up on #388). The size,
  rate and timecodes are unchanged.
- **Tests**: `program_uyva_tests.rs` (exact pins worked by hand: the
  layout, `alpha8`, `straight`, the cover, an opaque picture, a
  pillarbox, the straight one-side fade, any band count, a picture that
  is not whole, an odd width, `cover_of` of every kind of side), and the
  wire re-pinned in `program_output_tests*.rs` / `program_bus_tests.rs`
  (the tests read the UYVA back as NV12, `uyva::nv12_of_uyva`, exact where
  it is opaque or a bar, and its alpha plane;
  `program_output_tests_fhd.rs::a_4_by_3_picture_s_bars_reach_ndi_transparent`,
  the fade between sizes: the 21:9 side's bars at α 128 with the incoming
  side's own colour).

## API + UI

- `GET /api/v1/program` → `{ndi_name, source, previous, cut_boundary_100ns,
  health{forwarded, filled, late_dropped, resyncs, coalesced, cuts,
  submitted, connections, last_stamp_100ns, timing{…} (#210, the sender's
  per-boundary stage timing, `vban-out.md`)}, degraded_reason (#221 B4
  step 6, "SP-program's receiver" below), outputs[…] +
  audio_network_rate + outputs_problems (#233, `audio-outputs.md`; #210's
  top-level vban{…} moved into outputs[i].vban), input{…}
  (#212), remote{…} (#213), transition{…} (#215), max{…} (#223 S2,
  `gpu-max.md`), ndi{…} (#279 P1b, below), cut_refused[{source, reason}]
  (#221, below)}`;
  `POST /api/v1/program/cut {"source": pid}` → 200 + that body, 404
  unknown playlist, 409 for a playlist that is inactive or whose scene
  catalog names no scene (#221 ROZHODNUTÉ 6022247729: every consumer takes
  SP-program, so the cut would black them all; `remote-control.md` "The
  dashboard cut on the same path"). Source `-1` is the #212 NDI input "OBS
  manuál" (404 unless it is enabled with a source) — see `ndi-input.md`.
- #228: both answers also carry `burn_on`, `burned_boundaries` and
  `on_air_item` (the item the sender last put on the wire); `POST
  /api/v1/program/burn {"on"}` switches the 911014 burn —
  `test-item-burn.md`.
- `cut_refused` (both answers): every playlist a cut refuses now, in id
  order, `reason` `playlist_inactive` / `no_scene`
  (`program_switch::refused_sources`, the cut's own `cut_scene` rule;
  `null` when the playlists cannot be read).
- The ONE cut path is `program_bus::persist_and_cut` (persist first, then cut),
  shared by the API and the #213 Companion remote control (`remote-control.md`).
  #221: it takes the scene name the cut is published with ("What is on air"
  below). #221 L4a: the API reaches it through the switch path
  (`program_switch::switch_source(pool, bus, source, Via::Dashboard)`,
  under `switch_order`, recorded as `remote.last_remote_cut`; since B4 step
  6 cg OBS is told nothing) — `remote-control.md` "The dashboard cut on the
  same path".
- #221 B4 step 6 deleted `ProgramBus::legacy_cg()` (`playback/legacy_cg.rs`,
  SongPlayer's record of what it told cg OBS, the `legacy_cg {shown}` answer)
  with the mirror it recorded (`remote-control.md`, "Deleted at B4 step 6").
- The stamps `ProgramBus::status()` and the cut answer show
  (`cut_boundary_100ns`, `health.last_stamp_100ns`,
  `transition.active.start_boundary_100ns`) are WIRE stamps
  (`ProgramStatus::on_wire`, #224 part 2): what a receiver sees, the
  internal boundary + D(K_F), floored. `ProgramCore::status()` stays
  internal.
- `/api/v1/ndi/health` stays an array of per-pipeline snapshots (consumed
  by sp-ui + e2e); #221 lane 3 removed its sender fields (`connections`,
  `sender_url`, `burn_on`, `recovery_step`): the receivers are SP-program's,
  here.
- sp-ui `ProgramControl` (#379: the program bar of EVERY page, its state, cut
  and button in `components/program.rs`, `sp-ui-frontend.md`; testids `program-control`,
  `program-source`, `program-cut` + `data-playlist-id` + `aria-pressed`,
  `program-error`) reads the app's one poll of `GET /api/v1/program`.
  #221: a playlist listed in `cut_refused` has its `program-cut` button
  DISABLED (`prop:disabled`, a per-button `Memo` of
  `ProgramState::refusal`) with the reason's Slovak `title`; the rest keep
  "Strih na program". The reason codes AND the Slovak texts are ONE
  vocabulary in `sp_core::program_refusal` (`PLAYLIST_INACTIVE`,
  `NO_SCENE`, `refusal_text`, `cut_button_title`; unit-tested and
  mutation-gated there, sp-ui has no unit tests), which the server's keep
  reasons re-export (`program_switch::{PLAYLIST_INACTIVE, NO_SCENE}`). It
  reads the polled answer, never `store.playlists` (loaded once at app
  start, never refreshed). Nothing is disabled before the first poll (or
  while `cut_refused` is `null`): a cut the server refuses then (409, told
  apart by `api::post_json_status`, which keeps a non-2xx answer's status
  and body) shows "Strih odmietnutý: <why>" on `program-error`, `<why>` =
  `refusal_text` of the 409 body's `reason` (the generic text for a body
  it cannot read).
  The mock (`e2e/mock-api.mjs`) keeps program state in memory —
  `POST /__mock/program-reset` in `beforeEach`/`afterEach`. It mirrors the
  refusal (`cutRefusal` = `cut_scene` over `SceneCatalog::new`: blank
  names, then grouping by the untrimmed ASCII-folded name; `cut_refused`,
  409 + a keep) and has the opt-in fixture `POST /__mock/fixture {mode:
  "refusals"}` (the 3 default playlists + 30 "Archív" inactive + 31 "Bez
  výstupu" with no NDI name; reset to `default` in `afterEach`) and the knob
  `/__mock/program-refusals-hidden {hidden}` (`cut_refused: null`; reset by
  `/__mock/program-reset`). The cut body (`/__mock/program-last-cut`) is
  recorded before the refusal, so a spec proves a disabled button posted
  nothing (`program-control.spec.ts`).

## What is on air (#221 L1, design record 5873773896 §1b, §1d)

- `ProgramBus` publishes an `OnAir {seq, source, scene}` on a
  `tokio::sync::watch` (`playback/program_on_air.rs`; `on_air()` = a
  receiver, `on_air_now()` = a copy). It is published INSIDE `cut` (under
  the state lock, so in cut order) and `select_initial`, and `seq` grows on
  EVERY publication — also a cut to the source already selected (a bus
  no-op: `ProgramCore::cut` returns `false`, `health.cuts` does not move),
  so a same-scene press is still an event, and a manual → manual press
  (-1 → -1) publishes the new scene name.
- Always `send_modify`, never `send`: `send` DROPS the value while no
  receiver exists, and `restore_selected_source` runs in `start_program`
  before any task subscribes.
  `the_startup_selection_is_published_before_anyone_subscribes` pins it.
- Every publisher names the scene: `persist_and_cut(pool, bus, pid, scene)`
  / `ProgramBus::cut(pid, now, scene)` / `select_initial(pid, scene)`. A
  press passes the scene pressed (a playlist's by its catalog name;
  "OBS manuál" itself passes none); the restore the playlist's catalog scene
  (`scene_catalog::scene_of_source`, `None` for -1), the dashboard cut the
  same through `switch_source`'s catalog read (L4a). (The OBS follow, which
  published the cg OBS scene it followed, is deleted, #221 L5.) Tests that
  do not care pass `None`.
- `program_on_air::program_scene_name(&OnAir)` is the ONE name resolver:
  the scene, else "OBS manuál" (`PROGRAM_INPUT_LABEL`) for -1, else none.
  It never asks cg OBS.
- The scene catalog (`playback/scene_catalog.rs`): a scene is a PLAYLIST
  scene when exactly one ACTIVE playlist's `ndi_output_name` equals it,
  ignoring ASCII case (only ASCII folds); its name is that NDI name
  lowercased. An empty or shared NDI name names no scene (WARNed once per
  process per conflict). Pinned with the 10 live names.
- `ProgramBus::switch_order` (a `tokio::sync::Mutex`) orders the scene
  switches of the #221 switch path (`remote-control.md`). It is separate
  from `cut_serial`, which only orders persist + cut.

### Blank, SongPlayer's own black (#245)

- `PROGRAM_BLANK_ID` = -2, scene and label `PROGRAM_BLANK_LABEL` = "Blank"
  (`sp_core::config`, `is_blank_scene`: ASCII case ignored). NOTHING ever
  offers under -2, so the bus's standby fill does it all, on time
  (`fill_due`: never offered → missed once reached): the canvas black on
  `SP-program`, `MaxJob::Black` on MAX, silence to every audio output. No
  producer, no thread — never add one.
- A press of `Blank` (facade) or `{"source": -2}` (dashboard, always
  accepted) cuts with the scene `Blank`, action `blank`; cg OBS is told
  nothing. The catalog's `SceneKind::Blank` wins over a playlist whose NDI
  name is "Blank" (that playlist names no scene, a logged conflict).
- Blank owns no wall (`wall_owner` filters -1 and -2): the playlist cut
  away gets its OFF (held / paused), nobody writes lines, title, Presenter.
- A fade INTO Blank never waits for a cue (`Window::cued`: black is always
  ready); a fade out of it waits for the playlist's cue as usual.
- The restore publishes a persisted -2 as `Blank` (`scene_of_source`, no
  store read). The facade appends `Blank` to cg OBS's `GetSceneList` when
  cg OBS lists none (`protocol::with_blank_scene`, uuid
  `songplayer-blank`). The dashboard's Program control lists it last,
  always (`program-cut` `data-playlist-id="-2"`).

## The playback authority (#221 L4b, design record 5873773896 §1e)

SongPlayer's own program decides what PLAYS (the OBS→engine bridge,
`scene_change_commands` and `EngineCommand::SceneChanged` are deleted; a cg
OBS disconnect pauses nothing). #221 L6 deleted cg OBS's scene detection
itself: the OBS client no longer reads cg OBS's program at all
(`obs-ndi-health.md`).

- **On air** = `program_on_air::on_air_set(&on_air)`: SP-program's source
  when it is a playlist, ALONE (-1 "OBS manuál" is none), so the set has at
  most one member. #221 B4 step 6 (owner directive 5999795799: every
  consumer takes SongPlayer's program; cg OBS is only the NDI input) deleted
  the union with `legacy_cg.shown`, the playlist SongPlayer had last told cg
  OBS to show: a dashboard cut to -1 no longer keeps cg OBS's playlist
  playing, and a press no longer leaves BOTH playlists on air until cg OBS
  answered the mirror. A playlist off the program plays for nobody; the
  outgoing one of a cut is held only by its window (`Hold::Until`).
- **The task** `program_authority::run_program_authority` (spawned in
  `start_program`, after the restore) watches `ProgramBus::on_air()`. Its
  first value (the restored program) and every change become
  `PipelineEvent::OnProgram(bool)` on the engine's OWN event channel
  (`on_air_changes(previous, current, cut_to)`: OFF for every playlist that
  left, then ON for every playlist that entered and for `cut_to`, the
  source of a NEW publication (the task tracks `seq`) = the re-kick, so a
  press of the scene already on air plays a playlist paused out of band).
  So a press's OFF and ON come from ONE change, the OFF first.
  **A member nobody cut to is never re-kicked** (review round 1, F1): a
  playlist the operator PAUSED must not start a new song (its resume point
  lost). It ends on shutdown or when the engine's channel is gone.
- **The engine drops a stale event** (`PlaybackEngine::on_program`): ON
  only while the playlist is on air, OFF only while it is not — "on air"
  being the set the task last DIFFED (`OnAirPlaylists`, the engine's
  `on_air`, written by the task BEFORE it sends that value's events), never
  the live bus (review round 1, F2). The bus can change and change back
  between two task wakes (the watch coalesces) and the task then sends
  nothing, so an event checked against the live bus could be dropped with
  no newer one behind it; against the diffed set a dropped event always
  has one. So once the task diffed a cut to it, the selected source is
  never taken off program — `Hold::OnProgram` / `CUT_SETTLE` are deleted
  (`program-transition.md`) — and a hold's re-check (`scene_off_recheck`)
  leaves a playlist in the diffed set alone even while its scene is still
  off: its ON is queued behind the re-check (review round 2: A→B, A
  pressed again inside B's window). The window left is the task's own wake
  latency: an OFF or a re-check handled after a cut back but before the
  task diffed it pauses the playlist, and the ON then starts a new song.
- **The wall after an OFF** (`scene_off::wall_after_scene_off`, review
  rounds 3-4): with a playlist still on program (in the diffed set) its due
  title is re-synced, none due fades the outgoing title, and its line is
  re-sent at once; with none (the usual press since B4 step 6: the OFF is
  handled before the incoming ON) the title fades and the lines are hidden.
  Details in `program-transition.md`, "The wall after an OFF".
- **One wall owner** (release 0.69.0 review 🟡 2, design record 5908252887
  item 2). There is ONE LED wall, ONE title clip and ONE stage display. So:
  - `program_on_air::wall_owner(&on_air)` (pure, next to `on_air_set`) =
    SP-program's source when it is a playlist, else none (-1 "OBS manuál",
    or nothing selected). #221 B4 step 6 deleted its fallback to
    `legacy_cg.shown`;
  - the authority publishes it with the set (`OnAirPlaylists::publish`,
    before that value's events; the log line carries `wall_owner`);
  - `OnAirPlaylists::may_write_wall(pid)` = `owner == Some(pid)`: only the
    owner writes the shared outputs — the `ShowSubtitles` / `HideSubtitles`
    dispatch and the Presenter push (`position_update.rs`), the song-end /
    PlayVideo clear of both (`clear_lyrics.rs`), both title timers
    (`title_timers.rs::WallGate`, read when they fire), the Play re-sync
    (`resync_after_play`) and a re-sync's title candidates and lines
    (`recovery.rs::title_candidate` / `on_program_lines`, so also the
    Resolume recovery and `wall_after_scene_off`);
  - the set has one member now, so the gate's work is the moment of a cut:
    the authority publishes the new owner BEFORE it sends the outgoing
    OFF, and until that OFF is handled the outgoing playlist (still flagged
    on program) writes none of them; its dispatch forgets what it last
    sent, so the moment it owns the wall again its current line goes out.
    A playlist played off program by hand writes none of them (it keeps
    its own karaoke WS);
  - the new owner's ON re-syncs the WHOLE wall at once
    (`scene_off::wall_after_owner_on`, review rounds 1-2): the title (a
    playing owner's scene-on already sends its `Resync`; an owner that
    plays nothing sends one naming no title), the line
    (`resync_wall_lines`, the line step `wall_after_scene_off` also runs:
    the owner's line, or one `HideSubtitles`) and the stage display
    (`resync_presenter`: the owner's line at its last position, recorded as
    its Presenter dedup key, or `presenter::push_empty`). Nothing of the
    old owner stays frozen on the title clip, `#sp-subs` or the stage
    display;
  - an OFF that leaves another playlist on program ends with
    `resync_presenter(owner)` (review rounds 3-4): it repeats the owner's
    line, or clears the stage display while the owner is in a blank
    stretch;
  - with NO owner (-1 "OBS manuál" on program, nothing on air, or before
    the authority's first value) NOBODY writes them (ROZHODNUTÉ 6002459249,
    #221 lane 2; before, no owner restricted nothing and a song played off
    program by hand fed the Presenter under "OBS manuál"). And an OFF that
    leaves no owner (a cut to "OBS manuál") blanks the stage display too
    (`presenter::push_empty` in `scene_off`, the OFF half every authority
    OFF goes through; `wall_after_scene_off` hides the title and the lines),
    or the old owner's last line would stay there for the whole manual
    scene. A press's OFF (the next owner already
    published, its ON queued) leaves the display to that ON
    (`wall_after_owner_on`): no blank flash. An engine unit test that wants
    a wall write therefore puts its playlist on air as the owner first
    (`PlaybackEngine::put_on_air_for_test`), as production does before its
    ON. Review round 2 of lane 2 moved the blank from `wall_after_scene_off`
    (run only for a playlist whose scene WAS on program) to `scene_off`:
    a press P → Q and a cut to "OBS manuál" before Q's ON was handled (Q's
    ON is then dropped as stale) left P's line on the stage display — P's
    OFF came while Q owned the wall, and Q's OFF found Q's scene never on
    program (`an_off_that_leaves_no_owner_blanks_the_stage_display_even_unflagged`).
    The authority sends an OFF only for a playlist that left the on-air
    set, so no other OFF reaches it.

  Pinned by `program_on_air_tests.rs` (the set and owner table),
  `program_authority_tests.rs` (the task over a real bus, its owner) and
  `tests_wall_owner.rs` (a child of `tests_scene_change.rs`: the line +
  Presenter, a playlist that comes to own the wall, the song-end clear, both
  title timers, the new owner's ON (`the_new_owner_s_on_re_syncs_the_wall_s_line`,
  `a_new_owner_that_plays_nothing_takes_the_old_owner_s_title_down`), an
  owner change by an OFF (`an_owner_change_by_an_off_re_syncs_the_stage_display`)
  and the recovery), plus the no-owner rule
  (`with_no_wall_owner_a_playlist_played_off_program_feeds_no_presenter`,
  `with_no_wall_owner_a_playlist_still_on_program_writes_nothing`,
  `the_last_owner_s_off_blanks_the_stage_display`,
  `an_off_with_the_next_owner_on_its_way_leaves_the_stage_display`,
  `an_off_that_leaves_no_owner_blanks_the_stage_display_even_unflagged`).
  The owner tests publish a two-member set with an owner directly
  (`OnAirPlaylists::publish`): no production value has two members any
  more, but the gate is the same, and it is what the cut moment above
  relies on. The no-owner tests publish nothing on air with no owner
  (`publish(∅, None)`), or one playlist (`put_on_air_for_test`). A test
  that only `replace`s the diffed set (`#[cfg(test)]`) publishes no owner,
  so nobody writes the wall there (the stale-check and re-check tests).
- **A runtime pipeline** (`EnsurePipeline`) of a playlist already on air
  whose scene is not flagged runs `handle_scene_change(pid, true)` itself
  (its ON came before it existed). An ON for a playlist with NO pipeline
  creates it (`ensure_pipeline_for_playlist`, then the same guard): a
  playlist made active after the startup pipelines were created has none
  (review round 1, F3; then it was the #196 startup senders' 45 s budget).
- **A manual ▶ claims nothing** (`PlayEvent::Start`: WaitingForScene +
  Start → SelectAndPlay; `handle_engine_play` fires `VideosAvailable` +
  `Start`). Off air the playlist plays OFF program: `scene_active` stays
  false, no title goes to the wall, the WS state is `WaitingForScene` with
  transport `Playing`, which the Player labels "Hrá mimo programu"
  (`sp-ui` `player.rs`; "Pozastavené (mimo programu)" otherwise, #266 —
  it read "Čaká na scénu"). The mock's `/play`
  models it from its program source (`e2e/player-off-program.spec.ts`).
  An off-air ▶ on a playlist with no normalized video yet parks it in
  WaitingForScene, and `on_video_processed` wakes only on-program
  pipelines: the operator presses ▶ again once a video is ready (before
  L4b the ▶ claimed program, so the download started it).
- **The WS state follows a scene flip** (`engine_play.rs::broadcast_scene_flip`,
  called at the end of `handle_scene_change`, review round 6). A ▶'d
  playlist that then goes on air stays `Playing`, so `apply_event` (which
  broadcasts only a raw state change) told the dashboard nothing and it
  kept "Hrá mimo programu" for the rest of the song; a hold stays `Playing`
  until its pause. The flip itself is broadcast when the raw state did not
  change but the wire state (`play_state_to_ws`) did, so a pause or a new
  song is still broadcast once. The mock models it: a program cut to a
  playlist its `/play` started off air broadcasts `Playing`. Every engine
  `PlaybackStateChanged` goes through `engine_play.rs::broadcast_state`
  (review round 7): a new broadcast site calls it, never builds the
  message inline (#225 unit 2: a playlist with NO pipeline goes through
  its sibling `broadcast_idle`, `dashboard-ws.md`). #225: it sends through
  `send_dashboard`, which records
  it for the WS on-connect replay (`dashboard-ws.md`), so a new dashboard
  is told the same state. The replay (`DashboardReplay::replay`) rebuilds
  the message from that record, and makes up an `Idle` for a playlist the
  engine never told; it no longer reads the NDI-health sample.
- **`/api/v1/status`**: `active_scene` = the one resolver,
  `active_playlist_ids` = the on-air set (at most one playlist;
  `api/routes_status.rs::on_air_fields`; `routes.rs` is at the cap). A
  post-deploy read right after a press still waits for the engine's view
  to reach the scene (the authority's wake lags the facade's answer):
  `readEngineActiveScene` / `waitEngineActiveScene` in
  `e2e/program-state.ts` (#229: shared by `post-deploy.spec.ts` and the PP
  subset; two playlists read as "not settled", which no longer happens),
  the A/V gate's baseline poll (`length === 1`).
- **No startup re-mirror any more.** L4b's `program_switch::remirror_on_air`
  (main-session decision 1, comment 5884501960: send the restored
  playlist's scene to cg OBS once, so `legacy_cg.shown` was what cg OBS was
  told) is deleted with the mirror (B4 step 6): a restart never moves cg
  OBS off whatever manual scene it shows.
- Tests: `program_on_air_tests.rs` (the set + changes tables, SP-program's
  playlist alone owns the wall), `program_authority_tests.rs` (the task over
  a real bus: first value, every change, the re-kick, -1 takes the playlist
  off air, the diffed set, shutdown / gone engine; the engine's stale check
  against the diffed set on an in-memory DB, the lazy pipeline, and — task
  + engine together — a paused playlist through cuts that did not press
  it), `tests_runtime_pipeline.rs`, `tests_play_video.rs` (the off-air ▶),
  `routes_tests.rs` (status: SP-program's playlist alone, none for -1).

## The per-boundary trace (#147, design record 6051091817)

The instrument for SP-program's clumped arrival at strih's receiver (bursts
of empty 33 ms ticks and shed frames, mostly around an on-air song start).
`health.timing` keeps only each figure's worst; the trace keeps the
per-boundary SEQUENCE. It fixes nothing: the cause is a later unit.

- **The ring** (`playback/program_trace.rs`, pure, Linux-tested):
  `ProgramTrace` on `ProgramBus::trace()`, a preallocated ring of the last
  `TRACE_CAPACITY` = 18 000 boundaries (10 min at 30 fps, ~1.9 MB). Every
  slot is a seqlock of `AtomicU64`s: its sequence is odd while it is
  written and grows by 2 per record. A reader drops a slot that is being
  written or was written again while it read it, and a record whose index
  is not the one asked (overwritten). So a reader never blocks the sender.
- **One writer.** `ProgramTrace::writer()` hands out the only
  `TraceWriter` (a flag; dropping it frees it). The `SP-program` thread
  takes it (`ProgramOutput::with_trace(bus.trace())`; with another alive it
  writes nothing, WARNed), and `serve(job, source, now)` writes the record
  AFTER the NDI submit returned: no allocation, no log, no lock it could
  wait on (the song mark is only `try_lock`ed).
- **A record:** the boundary (timeline), its wire stamp (under the K_F read
  at the write, just after the submit: only a date step registered in
  between makes it differ from the sent stamp), `utc_ms` = the fleet label
  of the submit return, the other four `BoundaryMarks` instants as µs
  after the boundary (signed), the source, `kind` (`src`; `cut` = a
  forward of another source than the record before; `fill`; `fade`),
  `live`, and `song`.
- **The source is decided when the bus COMMITS a boundary**
  (`ProgramCore::commit(job, source)`; the queue holds `(ProgramJob,
  Option<i64>)`, `take_queued`, `Take::Job(job, source)`): the owner of a
  forwarded boundary, a held window boundary's `from`, a mix's `to`; a
  fill names the side on air (`fill_source`: a window whose cue waits or
  was frozen names its `from`, as its held boundaries do; any other fill
  its owner, none before a source is selected). Never `owner_of` at take
  time: the outgoing source's segment is pruned as soon as its own last
  boundary is committed (the next boundary is the new owner's), so its
  last boundaries would read as nobody's (`program_trace_tests_bus.rs`).
- **The song mark.** The engine's `Started` arm calls `trace_song_start`
  before any await (`handle_pipeline_event.rs`): a playlist in the
  authority's on-air set, not paused, with a `current_video_id` →
  `ProgramTrace::mark_song(pid, video_id)` (the DB `videos.id`). The writer
  puts it on that source's next LIVE record (a live forward, or a fade whose
  incoming pair is live), once. `pipeline_paced.rs` sends `Started` before
  the song's first live emit, so that is normally its first boundary on
  program. A resume (a Play from a position) answers with a `Started`
  too, so it is marked the same way: `song` (and `clumps.songs`) is every
  decoder open on program, not only a new song. A mark not taken within
  300 boundaries (10 s) is dropped. The engine `lock`s the mark; the
  writer only `try_lock`s it (a held mark goes on the next boundary).
- **The API** `GET /api/v1/program/trace?from_utc_ms=&to_utc_ms=`
  (`api/program.rs` → `TraceAnswer::build`): the records whose `utc_ms` is
  in `[from, to)`, oldest first, as compact rows: `{from_utc_ms, to_utc_ms,
  clamped, max_span_ms, capacity, held, oldest_utc_ms, newest_utc_ms,
  clumps{boundaries, late, close, songs}, columns[12], rows[[…]]}`. `to`
  defaults to now, `from` to 2 min before `to`. A window over 2 min ends at
  `from` + 2 min with `clamped: true` (page on with `from` = the last
  `to`). The bounds are taken as text and parsed there: a non-integer or a
  `from` after `to` is a 400 with a fixed text, never the value sent. The
  mock (`e2e/mock-api.mjs`) serves the same shape with no rows.
- **The clump detector** (`ClumpFlags`): `late` = the job taken more than
  one slot (33 333 µs) after its boundary; `close` = the submit returned
  under 10 ms after the record before's (timeline instants, not the
  offsets). A window's first row is compared with the record before it in
  the ring.
- **The minute line** (`playback/program_trace_log.rs`, a task started by
  `start_program`): every 60 s it sums the records written since the last
  summary (`MinuteLog`, which carries the last record across the edge) and
  writes ONE INFO `program trace: a minute held clumped boundaries …`
  (`boundaries`, `late`, `close`, `songs`, `from_utc`, `to_utc`) only when
  one of them was late or close. Never a line on the boundary path.
- **Reading it on the box** (main session ops): pull the 2 min around a
  bursty strih 5 s audit line and find the song start (`song`). A run of
  `late` rows followed by `close` ones is a clump the sender made:
  `taken_us` large with `submitted_us − submit_start_us` small is upstream
  of the sender (a late source or release); `submitted_us −
  submit_start_us` large is the video side (a fit, a fade, the NDI call).
  `wire_100ns` is the stamp strih's FIFO sees. Rows with no clump in a
  bursty strih window put the cause after the sender.

## SP-program's receiver (#221 B4 step 6, `ndi_health_expect.rs`)

Every consumer takes `SP-program` (NDI: the Presenter, strih, the stream)
or `SP-program-MAX` (Spout: the LED wall); a playlist has no NDI output of
its own (#221 lane 3, `obs-ndi-health.md`). So the receiver the box must
have is SP-program's:

- `health.connections` = the `SP-program` sender's receiver count, polled
  about once a second by the program thread (`ProgramBus::set_connections`);
  0 until the first poll, which `health.receivers_polled` (serde-skipped)
  tells apart; with no sender at all (no NDI SDK, the sender or its thread
  could not be created) `spawn_program_thread` sets a polled 0 at once
  (review round 2), so the reason below is named instead of never;
- `GET /api/v1/program` → top-level `degraded_reason` =
  `program_degraded_reason(source, polled count)`: `"no NDI receiver on
  SP-program"` while a source (a playlist or -1) is on program and the
  polled count is `< 1`, else `null` — also before the first poll (review
  round 1: it used to name the initial 0 for about a second after a start);
- `ProgramCore::set_connections` logs `log_program_receivers`: a WARN when
  SP-program turns dark (a source on program with no receiver: the first
  poll, the last receiver gone, or a source come on program with none —
  `receivers_dark` keeps the state between polls), an INFO when the first
  poll finds a receiver or the first one comes back — decided by the pure
  `ndi_health_expect::receiver_log` (tested; the logger is `mutants::skip`);
  a start with a source on program logs the WARN, then the INFO when the
  receivers re-attach (the first poll runs on the first served pair);
- the post-deploy E2E gates it (`e2e/ndi-health-gate.ts::programReceiverVerdict`,
  `post-deploy.spec.ts` "SP-program has a live NDI receiver",
  `post-deploy-dabing.spec.ts`); the mock serves `degraded_reason` from
  `/__mock/program-connections` (reset by `/__mock/program-reset`).


## Tests

`program_bus_tests.rs` drives `ProgramCore` + a real `ProgramOutput` over
`MockNdiBackend`: source A frames are 4×2 NV12, B 8×2, the program's standby
black 2×2. Since #223 the sender puts every picture on the wire in its 2×2
canvas, so the wire size no longer names a boundary's owner: the rig's
`Program` records the size of the job each boundary handed the sender
(`shown_dims`: a source's own size, the standby's 2×2, a mix's incoming side
else its outgoing side), and `shown_dims` also asserts that every wire
picture IS the 2×2 canvas. Keep that pattern for any new case. Its rig
helpers (`b`, `job`, `frame`, `program`, `drain`, `shown_dims`, …) are
`pub(super)` and reused by the #215 siblings `program_bus_tests_transition.rs`
and `program_bus_tests_cue.rs`. A source whose own allocation must reach the
wire (`a_cut_to_an_idle_source_carries_its_standby_pair`) uses a canvas-sized
picture, as the paced idle black is FHD in production.

- **A held or slow `SP-program` NDI submit (#210):** `program_output_tests_order.rs`
  `HookedNdi` wraps `MockNdiBackend` and runs a hook inside every `send_audio`
  (the pair's first NDI call): a gate that holds the submit, or
  `SettableClock::advance` for a submit that costs N on a wall the test holds.
  Reuse it rather than adding a hold to sp-ndi's mock (a new `test_util`
  accessor needs its own sp-ndi test, `rust-workspace.md`).
- **Mock call-log gotcha (CI fail 26.9.):** a test that asserts the mock sender's LAST
  call (e.g. `send_video_flush`) must keep the owning output alive past the assertion —
  a thread closure that drops it appends `send_destroy` after the flush. Return the output
  from the thread (`let _out = thread.join().unwrap();`).

## The standby black is marked, so MAX draws it as Black (#279 P3a)

A pipeline's ONE standby black (`frame_buf::BlackNv12`: the idle fill,
the pre-roll, the consumer's fills) is built with
`SharedFrame::standby_black` (`is_standby_black()`); the program offers it
to MAX like any picture, and MAX composes it as Black (`gpu-max.md`, "The
producer device, the GPU sides on the API, the standby black"). A decoded
picture that happens to be black is not marked.
