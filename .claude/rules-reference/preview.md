# Full text of `.claude/rules/preview.md` (kept by `airuleset.py rules-split`)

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

## The offer seam (both taps, ONE call)

`preview.rs` owns the JPEG `PreviewTap` + the `PreviewRegistry`; the registry
ALSO owns the #178 `StreamTap` per playlist (`register_taps` / `stream`) so no
second registry is threaded through the near-1000-line `mod.rs`/`lib.rs`. The two
taps are bundled into `preview_stream::DecodeTaps` and passed as the single
tap-parameter slot through `PlaybackPipeline::spawn` → `run_loop` →
`run_loop_windows` → the decode producer.

The decode makes exactly ONE `taps.offer_picture(…, &audio_frames)`
call per frame: `paced_producer::DecodeProducer::next_item` offers on the
PRODUCER thread (`pipeline_paced::run_decode_producer`, off the emit /
delivery path entirely), before `to_paced_frame`. Past the video's end
(#257) each held step offers the HELD last frame and its audio through
the same `DecodeTaps::offer_picture`, so the preview keeps
its picture and its sound through a song's audio tail and its video feeder
gets a new canvas every frame period (it would restart the encoder after
10 s without one). (#221 lane 3 deleted the SDK-clocked
`pipeline::decode_and_send`, the other offer site.)

`offer_picture` fans out to: the JPEG tap (`preview.try_offer`), the stream video
tap (`stream.try_offer_video` → NV12→NV12 letterbox into a fixed 640×360 canvas),
and the stream audio tap (`stream.try_offer_audio` per post-mix `DecodedAudioFrame`).
The letterbox's placement (`placement_for`) is `playback::nv12_fit::aspect_fit`,
shared with the #215 `SP-program` fit: change it there, for both (the preview's
nearest-neighbour pixel copy stays its own).
Tapping BOTH audio and video at this ONE decode seam keeps them offered together,
so the two feeders, which both count SongPlayer's monotonic clock (#221, below),
keep A/V in sync, and it stays OFF the paced emit thread (which must never wait).

## #221 — one monotonic clock: a clock step must never move one input

**The preview encoder's video and audio count ONE clock, SongPlayer's
monotonic `Instant`. No input is ever stamped with the wall clock.** The
rawvideo input is read at `-framerate 25` (`PREVIEW_FPS`, = the output `-r`
and the 1 s GOP): one frame per 40 ms slot of the monotonic clock. The f32le
PCM input counts samples placed by the audio feeder on the same clock
(`AudioHold`, below). Never put `-use_wallclock_as_timestamps` back on any
input.

- **Why (the incident, 6.10.2026):** the video input used to carry
  `-use_wallclock_as_timestamps 1`, so ffmpeg stamped it with `av_gettime()`,
  the SYSTEM clock. The box's nightly UTC step (dantesync's date step at
  ~02:00:11Z, +0.84 to +1.54 s, the step genlock follows, #224) moved the video
  timeline alone. A running encoder then showed the picture seconds behind
  the sound for the rest of its life, and `post-deploy-preview.spec.ts:390`
  saw new pictures 6.19 s+ after a pause (CI run 37400177771, the first run
  whose preview child lived across 02:00:11). The pipeline had paused within
  ~150 ms (`preview-afeed level … samples=0`); the late pictures came out of
  the encoder. Root cause #221 comment 6008217701, decisions 6008231226 (one
  monotonic clock) and 6008679010 (A1, below).
- **A repeated picture is re-encoded differently, so a pixel-exact freeze
  needs a STARVED encoder (A1).** Writing the last picture again on every
  slot (the first #221 head) makes libx264 (500k VBV, 1 s GOP) re-encode it a
  little differently every few frames: the decoded 64×36 picture the pause
  E2E hashes changed on 78-96 of 150 repeats, longest stable run 120-560 ms
  (it needs ≥ 2 s). No x264 setting inside the #184 round F bitrate cap
  avoids that. So nothing is written until a NEW picture arrives: during a
  pause nothing is written, the encoder starves, and the picture holds
  pixel-exact (the gap is filled when the next picture comes, below),
  as before #221. Never make the feeder repeat a picture on idle slots, and
  never loosen the E2E's exact hash instead (rejected option A2: the talking
  head's slow motion is as small per frame as the re-encoding noise).
- **`preview_video_clock.rs::VideoClock`** (pure, Linux-tested,
  mutation-gated):
  - Frame 0 is the first canvas, at its arrival. Slot `k ≥ 1` is decided
    `k × 40 ms + 20 ms` (`DECIDE_LATE_US`, half a slot) after it. A canvas
    belongs to the first slot decided at or after its ARRIVAL
    (`offer(frame, arrival_us)`, `slot_of_arrival`), never one already
    written; the newest canvas for a slot wins, the ones it replaced are
    skipped and go back to the tap's pool (`StreamShared::recycle_frame`,
    #147 r10). So a slot never shows a picture from after its decision:
    picture − slot is −22..+18 ms at 24 fps and −7..+20 ms at 30 fps (a
    time-of-call rule put a 24 fps picture up to 60 ms early, review
    round 2).
  - **A canvas due for a decided slot is never replaced (review round
    3).** The pending canvases are a QUEUE, one per slot, oldest first:
    `offer` replaces the newest pending one only when the new canvas is
    for the SAME slot; when that slot was decided before the new arrival,
    the pending canvas is due and stays, and the new one queues behind
    it. The feeder's timer can wake well after a decision (15.6 ms on
    Windows) while a canvas wakes it at once, so a newer canvas often
    arrives first: replacing unconditionally threw the due picture away
    (at 30 fps with a 15.6 ms late timer, 9 of 25 slots repeated).
    `take_due` / `must_restart` / `wait_us` read the OLDEST pending
    canvas, so one wake can write a fill and then several due canvases.
  - The next new picture after a gap (a pause, a decode stall, a write that
    blocked, a source below 25 fps) first fills every slot decided before it
    arrived with the LAST written picture (`take_due` returns it with the
    count), then takes its own slot once that is decided: the video counts
    every slot and stays on the audio. That is what ffmpeg's `cfr` did with
    the wall-clock stamps. Every replaced fill picture goes back to the
    pool (`released`, a stack popped until `None`: two writes in one wake
    replace two).
  - **A gap is counted for half a second only, on BOTH inputs (#387).** Every
    time both feeders use is a media time: `preview_media_clock.rs::MediaClock`,
    the monotonic clock that stands still once no canvas came for
    `GAP_HOLD_US` (500 ms) and runs on with the next one. So a pause, a seek
    or a time nobody watched costs at most 13 repeated pictures and ~0.7 s of
    silence, whatever its length, and both inputs skip exactly the same time.
    Media time then runs behind the wall by what was skipped; nothing reads
    the difference (the beacon counts fragments, the shim its own buffer).
    - Why: filling the whole gap sent a 4.8 s pause out as one burst (276-381
      KB in a second). Under the spec's 1 Mb/s throttle that is a round trip
      of 2.9-3.8 s in the real shim, past its 3 s rule: it reconnected and the
      picture was held (CI 51164630546, `max_burst=119`). A viewer who stayed
      through the pause got it as well as one who joined on the resume.
    - **Never freeze the clock while the video feeder is inside a write**
      (`writing` / `written`): ffmpeg reads no video while it opens and probes
      its audio input, and a frozen clock holds back the audio it waits for.
      A prototype that froze on "no canvas for 500 ms" alone deadlocked 10 of
      36 encoder starts (no init, a dead preview).
    - **Never freeze it before the child's first output** (`output`, called by
      the stdout reader; `has_output` is also the failed-child signal): ffmpeg
      writes its init only with ~1.3 s of audio, so a pause in the first ~0.4 s
      gave none until play resumed. The init now comes ~1 s after the first
      picture, and the resume then brings 26-37 pictures (140-172 KB, RTT ≤
      1.24 s at 1 Mb/s in Chrome).
    - A canvas carries the time the seam offered it (`VideoCanvas::arrival`),
      like its sound, not the time the feeder woke.
    - `preview_feeders_tests.rs`: both rules against a fake encoder that reads
      no video until it has its audio.
  - What still makes a long gap is a write that BLOCKED (the clock runs then).
    Its fill is bounded: past `MAX_GAP_FILL_SLOTS` = 250 (10 s) nothing is
    written: `must_restart` → the feeder sets the run's `restart` flag and
    stops, `monitor_loop` returns `RunOutcome::Restart`, and `supervise` ends
    the stopped stream and starts a child for the viewers (they reconnect
    onto its init, ~1 s). It is not a crash: no restart budget is spent. With
    nobody watching it settles like any exit. `supervise` gives `Restart` its
    own arm and reads the viewers ONCE (review round 3: two reads let a viewer
    that subscribed in between take the crash path).
- **The feeder glue** (`spawn_video_feeder`, `mutants::skip`, in the same
  file): drains stale frames at connect, waits `clock.wait_us(now)` (0
  while a fill is due, until the oldest pending canvas's decision, else
  `IDLE_POLL_US`), offers every queued canvas with its arrival = when the
  decode seam offered it (a canvas wakes the feeder at once; the newest for a slot
  wins; the media clock hears of each one and of every write), checks
  `must_restart`, then writes every answer `take_due` gives
  (the fill, then each due canvas in slot order) and recycles every
  `released` picture.
  `first_video_us` = frame 0's arrival: the video timeline's origin, which the
  audio preroll (`audio_preroll_samples(gap, 0)`) aligns to. Feed-on-connect
  (finding 1 below) is unchanged: nothing is written before the first canvas.
- **Log lines:** `preview-vfeed: start … fps=25`, every 10 s
  `preview-vfeed: written repeated skipped max_burst queued` (`max_burst` =
  the largest gap fill in that window: 1 in steady play; a child's start
  shows one while ffmpeg opens its audio input; at most 13 after a pause),
  `preview-vfeed: a gap — written into neither input` with `skipped_ms`
  (#387), `preview-vfeed: the encoder stopped reading for over 10 s — a fresh
  child …` and `preview-encoder: a fresh child after a stalled one` (or `a
  stalled child with nobody watching — settling`).
- **Tests:** `preview_video_clock_tests.rs` (a pause writes nothing and the
  next picture fills the gap, 30 fps and 24 fps sources, an arrival exactly
  at a decision and 1 µs after it, newest wins + recycle, a stall, the
  250-slot bound and the restart, the wait, frame 0's origin, the stats
  window; round 3: a due canvas stays when a newer one arrives first, a
  feeder timer 0 / 2 / 15.6 ms late writes the same pictures at 24, 30
  and 60 fps (`one_second_late`), every replaced picture comes back;
  round 5: a newer canvas replaces only the newest pending one, never a due
  one, with two pending) and
  `preview_encoder_tests.rs::no_input_is_wall_clock_stamped_and_the_video_counts_the_output_rate`
  (+ the exact vector).
  `preview_media_clock_tests.rs`: the clock alone, and both feeders' state
  machines through one pause of 0-600 s (the burst, the silence, every
  picture's sound within 25 ms of its place).
- **Local proof of a resume** (#387): `--pause-at 10 --pause-ms 4800` (and
  `--gap fill` for the old behaviour) prints what the encoder sends then and
  the round trips on a `--link-kbps` link; `--dump` keeps the timed fragments
  to replay over a WebSocket to the shim in Chrome under CDP throttling, which
  reads higher than the script's ideal link (3.8 s against 2.2 s). Run many
  short starts too: the deadlock above showed only in some of them.
- **Local proof** (`scripts/preview_latency_repro.py`, dev1 ffmpeg 6.1.1,
  `--feeder g3 --source testsrc2 --pause-at 14 [--step-ms 1543 --step-at 6]`;
  the step is an LD_PRELOAD shim that moves only the ffmpeg child's wall
  clock; `pause_exact_picture_changes_after_last_new` decodes the whole
  64×36 picture like the E2E's hash):

  | | last new picture leaves the encoder | exact picture changes after it |
  |---|---|---|
  | old (wall-clock video), +1.543 s step | **3.95 / 4.97 s after the pause** (it trails the sound by 3.5-4.7 s) | n/a |
  | first #221 head (repeat on every slot) | 0.03-0.53 s after the pause | **the picture breathes** (78-96 of 150) |
  | #221 A1, no step / +1.543 s step | 0.44 / 0.45 s before the pause (the encoder starves) | 0 |

  The switch-mode A/V placement (`content_shift_s`, design = the 210 ms
  lead) stays within 0.22-0.25 s with and without the step, 24 fps too
  (the old feeder: 0.233 s). In every run (the old feeder too) the
  encoder's output drifts 0.5-1.7 % behind the wall on dev1
  (`video_output_behind_wall_s`), a harness property, not the feeder.
- **Box re-check after a change here:** the three `post-deploy-preview`
  tests (A/V sync, the lag readout, the 1 Mb/s link), the box log's
  `preview-vfeed` lines (in steady play of a ≥ 25 fps source `written`
  grows 250 per 10 s and `repeated` stays near 0 after the child's start:
  a growing `repeated` while playing means slots pass with no new picture,
  decode jitter or a regression of the round-3 rule; `skipped` ≈ 50 per
  10 s at 30 fps, ≈ 350 at 60 fps), and a pause of any length then play: the
  same `preview.ws` plays on in sync, the log says `a gap — written into
  neither input`, and `max_burst` stays ≤ 13 (#387).

## Iron rules (BOTH taps)

1. **An offer must never block the decode / producer / emit thread.** With NO
   viewer it is a single relaxed atomic load + return — no lock, no allocation,
   no channel touch (`StreamShared::has_viewer` / `PreviewShared::is_subscribed`).
2. **No encode on the decode thread.** The JPEG tap does a cheap NN downscale
   (JPEG encode is on its worker thread); the stream tap does a cheap NN NV12
   letterbox into a RECYCLED buffer (the H.264 encode is in the ffmpeg CHILD).
   Never move an encoder onto the decode thread.
3. **`pacer.rs` / `paced_output.rs` / FLAC / genlock stay byte-for-byte.**
   The preview adds exactly ONE `offer_picture` call per decoded frame (one
   `offer_picture` per held step past the video's end, #257).
4. **A full channel DROPS the frame, never blocks.** The stream video/audio
   bounded channels drop-on-full (the video feeder writes the newest canvas
   per 40 ms slot of the monotonic clock, #221); a lagging WS viewer is
   dropped by the broadcast relay and resyncs on the next keyframe fragment.
5. **Viewer-scoped, on-demand.** The stream encoder child spawns on the FIRST WS
   viewer and is killed `VIEWER_TTL` (5 s) after the last one leaves. The JPEG
   tap uses its own poll TTL. No viewer = no cost.

## Encoder child lifecycle (`preview_encoder.rs`)

- ONE bundled `ffmpeg` child per WATCHED pipeline. Reads raw NV12 (fixed 640×360)
  + interleaved-f32 48 kHz stereo audio over TWO loopback TCP listeners (we
  listen; ffmpeg connects back as client), encodes H.264 + AAC, muxes fragmented
  MP4 to stdout.
- Encoder ladder probed ONCE per process from `ffmpeg -encoders`:
  `h264_nvenc → h264_qsv → h264_amf → libx264` (libx264 adds
  `-preset ultrafast -tune zerolatency`). The chosen encoder is exposed on
  `/api/v1/status.preview_encoder`. Runtime fallback: a hardware child that dies
  before producing an init segment is retried once with `libx264`.
- Child is `BELOW_NORMAL_PRIORITY_CLASS | CREATE_NO_WINDOW` on Windows (never
  steal CPU from the NDI/emit threads; no console popup). NOT a heavy-slot member.
- **ffmpeg stderr is LOGGED, never discarded (#178 round 3).** `run_child` uses
  `Stdio::piped()` + a reader thread that logs each line at WARN with the stream
  label, rate-limited to the first 20 lines/child + a final "N more suppressed";
  args keep `-loglevel error`, so anything printed is a real error. Every box
  failure in this feature was a single stderr line thrown away by the old
  `Stdio::null()` — never re-add the null.
- The pure parts — the arg builder, the ladder selection, the `-encoders` parse —
  are Linux unit-tested. The child/TCP/feeder/monitor lifecycle is
  `mutants::skip` glue (box-verified) but compiles cross-platform.

### #184 — the encoder stop never strands a viewer (lifecycle lock)

The frozen-preview flake (#184 ROOT CAUSE 5989070744, box log 5.10.2026):

1. `monitor_loop` saw no viewer past `VIEWER_TTL` → `ViewersGone`, a
   lock-free 200 ms poll.
2. `run_child` tore the child down. Its init stayed cached until the stop-time
   reset.
3. `supervise` returned, and only THEN did `EncoderReleaseGuard` release the
   claim.

A viewer that subscribed in that window got the stale init ("viewer connected,
sent init segment" 23 ms before "child stopped"). Its `ensure_running` found
the claim held and started nothing, so no child ever ran for it: a preview
stuck at HAVE_METADATA, with pings still answered, so nothing reconnected. It
is a TOCTOU race, not load (the throttled E2E only lands in it because it
opens a preview right after the previous test closed one).

The rule (do NOT regress):

- **A run that ended with nobody watching is settled under ONE lock.** That
  covers the TTL stop AND a child that exited while nobody watched.
  - `StreamShared::lifecycle: Mutex<()>` is taken by
    `ViewerGuard::subscribe` (around the count) and by
    `StreamShared::settle_unwatched_run`. It is never taken on the offer
    path: `has_viewer` stays one relaxed load (iron rule 1).
  - The settle re-checks the viewers. With none it releases the claim
    (`UnwatchedEnd::Released`, the supervisor exits). With one it KEEPS the
    claim (`Restart`, the supervisor runs a new child for it). Which of the
    two lets the supervisor exit is the pure, tested
    `UnwatchedEnd::supervisor_exits`. The settle logs its outcome under the
    lock: `run settled with nobody watching — encoder released`, or `a viewer
    subscribed as the child stopped — keeping the encoder for a new child`
    (with `viewers`).
  - So a subscribe either lands before the settle (seen, encoder kept) or
    after the release (its `ensure_running` claims a fresh one). Never put a
    claim release back after the supervisor returns.
- **The relay is never reset under a viewer that may hold its init.** Once
  the child and its reader are joined, the stopped child's stream is ended:
  the settle calls `StreamShared::end_stopped_stream`, `supervise` calls it
  before a respawn or the libx264 fallback, and `give_up` closes the relay
  unconditionally instead.
  - The fallback's call is normally a no-op (that child produced no stdout).
    It covers the case where the monitor saw the exit before the reader
    marked output that it then ingests, an init included.
  - With an init still cached, `end_stopped_stream` CLOSES the relay and logs
    `stopped child's init closed` with `receivers`: 0 on an ordinary stop,
    more when a viewer joined as the child stopped. A viewer holding that
    init (and maybe the last fragments) sees `Closed`, its socket closes, and
    the shim reconnects onto the next child's init. A viewer still in
    `wait_for_init` does not read its (closed) receiver while it waits: its
    socket closes when the wait ends. That is right after it sends the next
    child's init, or at the latest at the ~10 s init timeout (`give_up`
    alike).
  - How fast the shim reconnects: a player that never reconnected does so at
    its next 1 Hz health tick (`msSinceLastReconnect` is null). Later
    reconnects wait `reconnectGapMs` (12 → 24 → 48 → 60 s), and an init alone
    does not reset that backoff, only a media fragment does. So a viewer
    closed twice in a row can take 12–60 s to recover.
  - With no init cached, the child produced nothing a viewer could hold, so
    the waiting viewers keep their stream.
  - `run_child` no longer resets the relay at stop. The decision needs "the
    relay still caches the init" to be true when it runs, so a stop-time reset
    would hide the stale init a viewer holds. The START reset stays: no viewer
    holds an init then.
- **The stream is ended BEFORE the claim is released, never after.** The
  settle (`end_stopped_stream`, then the release) and `give_up` (`close`, then
  `release_encoder`) both keep that order inside pure code.
  - It matters where the release is UNLOCKED (`give_up`, and the guard that
    calls it). In the reverse order a NEW supervisor can claim, start its
    child and cache its init, and the old supervisor's late close then wipes
    it. The new viewers wait for an init that never comes until the next TTL
    stop, and the review model also found two live supervisors.
  - Inside the settle the lock makes the order moot: a new supervisor's
    viewer must subscribe first, so it cannot claim before the lock is
    dropped. The settle keeps the order anyway, as the one rule.
- **`EncoderReleaseGuard` is the PANIC backstop only.** It calls `give_up` if
  the supervisor thread unwinds. Every normal `supervise` return has released
  the claim itself (settle or `give_up`), and the thread then sets
  `armed = false`. A second, unconditional release could free a claim that a
  NEW supervisor took in between, and two children would feed one relay.
  `UnwatchedEnd` and `supervisor_exits` are `#[must_use]`: a supervisor that
  ignored a `Restart` and returned would keep the claim with no child, and
  every later viewer would get no encoder.
- In the child-exited arm, `supervise` reads `has_viewer()` BEFORE any stream
  close. The close makes the viewers leave, so a later read would race their
  WS tasks and pick respawn-vs-settle at random. With nobody watching it logs
  `child exited with nobody watching — settling` before the settle.
- The `preview.ws` viewer lines carry `label` (`playlist-N`), so a viewer is
  tied to its encoder's `preview-encoder` lines. That covers connected,
  disconnected, no init, idle, init send failed, and lagged (DEBUG).
  `ensure_running` logs (DEBUG) when a viewer joins an encoder that is
  already claimed, the claim-vs-join branch this race hinged on.
- Tests (`preview_stream_tests_lifecycle.rs`, pure, no sleeps):
  - the window sequence: subscribe → stale init → settle = `Restart`, claim
    held, viewer's stream `Closed` (the settle alone ends it);
  - the no-init, no-viewer and released-settle-closes branches, `give_up`,
    and `supervisor_exits`;
  - two held-lock gates, each with a 200 ms safe-direction window: a
    subscribe waits for a settle in progress, and a settle waits for a
    subscribe in progress, then sees its viewer.

  `cargo mutants --in-diff --list` gives five viable mutants, all killed:
  `==` → `!=` on the settle's single `viewers` read, `end_stopped_stream →
  ()`, `give_up → ()` and `supervisor_exits → true / false`. The `lifecycle_lock`, settle and
  subscribe return-value mutants are unviable.

### Three earlier box findings — do NOT regress them (#178)

1. **Sequential TCP inputs → feed video ON CONNECT.** ffmpeg (as TCP client)
   opens its inputs sequentially: it connects input 0 (rawvideo) and
   `find_stream_info` reads frames from it BEFORE it opens input 1 (audio). So
   the video feeder must start the moment the video socket connects, THEN accept
   audio — waiting for both accepts first deadlocks (ffmpeg blocks probing an
   empty video input, the audio accept times out, no init segment).
2. **nvenc needs Nvidia driver 570+ → libx264 pinned.** The box's bundled ffmpeg
   `h264_nvenc` needs a newer driver than win-resolume has (`Required API 13.0,
   Found 12.2`); it selects at probe time but fails to OPEN at encode time,
   producing 0 stdout bytes. Fallback keys on a PER-CHILD "produced any stdout"
   flag (the relay's init is cached across children, so it cannot be the signal)
   and pins `libx264` process-wide once a fallback happens. The real fix is
   updating the box driver to 570+ (owner/host call).
3. **`-flush_packets 1`** — without it ffmpeg buffers the moof/mdat fragments on
   the non-seekable pipe (the init flushes at header write, fragments don't).

### A/V timestamps + alignment (#178 round 3) — PCM is NEVER wall-clock stamped

**The raw f32le PCM input keeps its SAMPLE-COUNT timestamps.** (Round 3 left
`-use_wallclock_as_timestamps 1` on the video input only; #221 took it off
the video too, see "#221 — one monotonic clock" above.) This is the round-3
box root cause: fed the production args, the box's ffmpeg build (`N-123867`, 2026-04)
muxes **ZERO audio packets** when the bursty PCM input is wall-clock stamped
(every `moof` carries ONE `traf` — video only — though the `moov` declares two
tracks). MSE's `buffered` is the INTERSECTION of the tracks, so an empty audio
track = nothing playable, forever (`readyState 1`, empty `buffered` — the whole
round-1/2 box symptom). Dropping the flag on the PCM input → 376 audio packets in
8 s. So `build_ffmpeg_args` takes NO `lead_ms` and emits NO `-itsoffset` (on the
box the audio `start_time` stayed 0.000 regardless of `-itsoffset`, so it was
never a dependable lever). The
`no_input_is_wall_clock_stamped_and_the_video_counts_the_output_rate` +
exact-vector tests pin this — never add wall-clock stamps to any input.

**A/V is aligned on OUR side by a silence preroll.** The audio + video are tapped
together at the ONE decode seam, but the paced decoder reads audio ahead of the
picture (#148 v4: `PACED_AUDIO_LEAD_MS = 250`), so at the seam the
`audio_frames` LEAD `video_frame` by `lead_ms` =
`preview_stream::decode_seam_lead_ms()` = 250 − 40 = **210 ms**. (History: 100
then 1500 on the SDK-clocked path, deleted by #221 lane 3; 0 on the paced path
before #148 v4.) The FIRST block after a start or seek covers from the frame's
own media time, not from +lead, so `AudioHold` can place it up to the lead
late. The G3 ±300 ms band then keeps or trims that. Box-check it with
`scripts/preview_latency_repro.py` across a song change or seek.
`decode_seam_lead_ms()` / `StreamShared::lead_ms()`, threaded
`ensure_pipeline_inner → register_taps → StreamTap::new`; pinned by
`tests_runtime_pipeline.rs::a_created_pipeline_registers_its_preview_taps_with_the_paced_lead`). Because the video feeder
starts on-connect BEFORE the audio input connects, the audio feeder measures how
far the video timeline is already ahead and PREPENDS silence to match:
`audio_preroll_samples(connect_gap_ms, lead_ms) = (min(gap,5000)+lead_ms)*48*2`
interleaved-stereo f32 samples (48 kHz stereo; gap capped at 5 s; exact-value
unit-tested, no equivalent mutants). The feeders also DRAIN any stale queued
frames/blocks on start so a previous viewer's backlog never front-runs the live
edge; the video feeder stores frame 0's slot (the monotonic µs of the video
timeline's origin, #221) for the gap.
**Since #184 round G3 the feeder calls it with `lead_ms = 0`** — the preroll is
the connect gap only and the lead (210 ms since #221 lane 3; 1500 ms on the
deleted SDK-clocked path the G3 measurement below was taken on) is HELD in the
feeder (see "#184 round G3" below); a lead-long silence preroll parked the
whole lead in the loopback socket.

### Fixed-stereo audio input (`to_stereo`, #178 Round 2)

The child's audio input is a FIXED 48 kHz STEREO f32 stream, so `offer_audio`
routes every post-mix block through the pure `to_stereo(samples, channels)`:
mono → each sample duplicated into L,R (a mono block forwarded verbatim would play
at DOUBLE speed); stereo → verbatim; any other channel count → dropped. Upmix uses
`flat_map` with no capacity hint (a hint multiplier would be an equivalent mutant).

## fMP4 relay late-join contract (`fmp4_relay.rs`)

`BoxSplitter` (pure, Linux-tested: split reads across buffer boundaries, 64-bit
`largesize`, poison on corrupt size) turns the child's stdout into ONE
`RelayChunk::Init` (`ftyp`+`moov`) then one `RelayChunk::Fragment` per
`[styp?][sidx?]moof mdat`. `FragmentRelay` caches the init segment and broadcasts
fragments; a late joiner receives the cached init THEN the next fragment (every
fragment is keyframe-aligned under `+frag_keyframe`), and a viewer that falls
behind the broadcast backlog is dropped (never blocks the reader).

## Release code review hardening (0.59.0, #178 items 11–17)

- **`BoxSplitter` poisons above 16 MiB (item 14).** `parse_box_header` and the
  init/fragment accumulators reject a declared size / accumulator over
  `MAX_BOX_BYTES = 16 MiB` (32-bit AND `largesize`) via the shared
  `exceeds_box_cap` — a corrupt/hostile stream can no longer make the splitter
  allocate gigabytes. `is_poisoned()` exposes the state for tests. Exactly 16 MiB
  is accepted; 16 MiB + 1 poisons.
- **`FragmentRelay::reset()` and `close()` (items 17, 12).** `tx` is now a
  `Mutex<broadcast::Sender>`. `reset()` clears the cached init and is called at
  each child's START (so a late joiner after a reset waits for the NEW init).
  The stop no longer resets: since #184 every stop goes through
  `StreamShared::end_stopped_stream`, or `give_up`'s unconditional close (see
  "#184 — the encoder stop never strands a viewer" above). `close()` clears the init AND drops the sender (replacing
  it with a fresh channel), so every connected viewer's `recv()` returns
  `Closed` and its WS handler closes the socket. It runs after every child run
  that still caches an init (`end_stopped_stream`), and when the supervisor
  gives up (`StreamShared::give_up`).
- **Encoder-child restart budget + drop guards (`preview_encoder.rs`, items 11,
  12).** The feeder/reader thread spawns return `io::Result` (no more `.expect`
  panic); a `ChildGuard` kills+waits the ffmpeg child on every early return /
  panic (std `Child::drop` does NOT), and an `EncoderReleaseGuard` gives the
  stream up (`StreamShared::give_up`: close, then release the claim) if the
  supervisor thread PANICS, so the claim can never stick and block future
  viewers. Since #184 the normal exits release the claim themselves and the
  guard is disarmed (`armed = false`); see the #184 section above.
  `supervise` respawns a child that died with viewers connected, at most 3
  restarts per rolling 60 s (pure `RestartBudget`), else `give_up`.
- **Preview audio continuity (item 15) — SUPERSEDED by #184 round G2.** The
  add-only `gap_fill_samples` is DELETED: it only ever prepended silence, so a
  late burst accumulated lag. See "#184 round G2" below for the two-way aligner.
- **WS keepalive + idle deadline (`api/preview.rs`, item 16).** The WS `select!`
  pings every 5 s and drops the viewer after 15 s of client silence (pure
  `is_idle`) — a half-open client can no longer keep the encoder child alive.
  Browsers auto-answer Ping with Pong, so the JS side needs no change.
- **JS append-queue cap (`sp-ui/preview_player.js`, item 13).** The MSE shim caps
  the append queue at 40 chunks (drops oldest, then clears the SourceBuffer range
  and resyncs at the next keyframe fragment) and re-pumps/maintains on a 250 ms
  interval, cleared in `destroy()`.

## MSE shim contract (sp-ui, #178 Round 2 + round-3 click-to-start)

`preview_player.js` = a MediaSource + SourceBuffer shim,
`video/mp4; codecs="avc1.42E01E, mp4a.40.2"`: append the init segment, then queue
fragments; live-edge chase when `buffered.end − currentTime > 2 s`; snap into the
buffered range when `currentTime < buffered.start(0)` (a live fragment can begin
at a non-zero media time — round 3); evict > 30 s behind. `PreviewPlayer(video,
path, startMuted)`. Wrapped by `components/preview_video.rs`.

**Round 3 — CLICK-to-start (zero cost with nobody watching).** The app's own
hidden Tauri webview is a PERMANENT viewer, so an auto-mounted preview ran an
encoder child 24/7 whenever anything played. So `playlist_card.rs` no longer
auto-mounts the `<video>` while Playing: a card whose pipeline decodes shows a
`preview-start` control ("▶ Živý náhľad"); clicking it (a real user gesture)
mounts the `<video data-testid="preview-video">` + player and starts it UNMUTED
(`startMuted=false`; the shim falls back to muted and keeps the `preview-unmute`
button if the browser still rejects the unmuted `play()`). A `preview-stop`
control unmounts it, and a playlist that plays nothing any more resets the
Player's `preview_on` signal (#266: `PreviewSlot::ends_preview`) — both fire
`on_cleanup` → `destroy()` → WS close → the encoder child dies. Fullscreen
button kept. The JPEG `<img>` path stays REMOVED from the card (no dual path).

## #266: the preview is offered only while the pipeline decodes

The owner at PP (13.10.2026) started "▶ Živý náhľad" on ytslow, PAUSED off
program, and the window stayed black. The Player offered it because its
`is_decoding` read the scene-aware WS `state` (`Playing | WaitingForScene` +
a song), and a paused off-program pipeline is `WaitingForScene` with
transport `Paused`. A paused pipeline offers the decode seam no picture, so
the feeder writes nothing (#221 A1), ffmpeg's probe of its video input never
ends, it never opens its audio input, no child of that viewer produces an
init (PP's log: `child did not connect its audio input` → `respawning` →
`encoder produced no init segment`, every 5 s), and the `<video>` stays
black. Design record: the `## Design (before code) — #266` comment.

- **ONE pure rule, `sp_core::player_view::preview_slot(state_known,
  has_song, state, transport)`** → `Pending` (not told yet, or decoding and
  its song not here) | `Offered` (transport `Playing` + a song: on program
  or off, the dub prepared off program included) | `Paused` (a song, not
  decoding) | `Idle` (nothing loaded). `PreviewSlot::text()` is the slot's
  line: "Načítavam…" / "Náhľad sa zobrazí, keď playlist hrá — tento je
  pozastavený." / "… — tento nehrá.".
- **`preview_view(slot, preview_on, showing)`** → `Video` | `Start` |
  `Placeholder`: a NEW preview mounts only on `Offered`; a preview ALREADY
  showing stays mounted through `Paused` — the same element holds its last
  picture (the starved encoder, #221 A1) and plays on at the resume; that
  is the #184 owner path `post-deploy-preview.spec.ts` "pause freezes the
  preview" pins on SNV (a teardown at the pause would break it and force a
  re-click after every resume). A preview never mounts anew on a paused
  playlist (a reconnect while paused shows the line and comes back at the
  resume). The Player reads both through Memos (Rule 1; `preview_view` is a
  Memo over its own last value: `Memo::new(|shown: Option<&PreviewView>| …)`).
- **`preview_on` ends only on `Idle`** (`ends_preview`), never while the
  state is unknown (a reconnect, #225) nor at a pause.
- **Not decided here (left as the design record says):** feeding the
  encoder the held frame so a preview STARTED on a paused playlist would
  show the frozen picture. The slot explains instead.
- **Tests:** sp-core `player_view_tests_status.rs` (the slot table, the
  lines, `ends_preview`, the 16-row view table, a pause and a reconnect
  walked step by step); mock E2E `e2e/player-paused.spec.ts` (chromium:
  the start control is codec-independent; the line on a paused and an idle
  card, the offer once ▶ plays it off program, a running preview's element
  kept through a pause and the resume).
- **PP's gate** (`e2e/post-deploy-pp-preview.spec.ts`, PP's subset, the
  `edge` project of `post-deploy-pp.config.ts`): the card of the playlist
  ON PROGRAM (its row "NA PROGRAME"), its preview to `readyState >= 3`,
  `currentTime` advancing, `webkitAudioDecodedByteCount` growing, then
  stopped. The target is the pure `pp-preview-gate.ts::previewTarget`
  (mock-suite unit spec `pp-preview-gate.spec.ts`): nothing on program, no
  health row, or a playlist on program whose health `transport` is not
  `Playing` FAILS naming it — the gate never switches a scene and never
  presses ▶ on PP's wall. `deploy-pp.yml` uses the Edge PP has (the paths
  Playwright's msedge channel looks in) and runs `playwright install
  msedge` only when it is missing (with `CI=true` that command re-installs
  Edge every run), a failed install failing the step by name. Not covered:
  the public `sppp.newlevel.media` path (Cloudflare) the owner uses.

## #279 P3b: the live preview of a GPU-decoded song

A song decoded GPU-resident (`video-decode.md` "GPU-resident decode")
hands the producer ring frames, not bytes. While somebody watches, the
ring's writer also makes each picture small:

- `SmallPicture::offer` (`paced_producer.rs`) tells the ring at every
  picture whether a viewer or a thumbnail poll wants them
  (`GpuFrame::want_small`). The first pictures after a viewer comes were
  written before that: `SmallRead::NotAsked`, no miss.
- The writer draws the slot into an NV12 of at most 640×360 and copies it
  to a staging texture, both the slot's own, UNDER THE SLOT'S KEY
  (`sp-gpu/src/win/small.rs`). Never read a slot outside it: a second
  consumer holding the key makes the compositor's 0 ms acquire fail, which
  is a black wall.
- The draws go through a deferred context, executed with the state
  restored: Media Foundation decodes through the same immediate context.
- The taps are offered a picture right after the decoder wrote it, BEFORE
  the 12-picture queue, so the graphics card has not drawn it yet. The
  producer reads it `SMALL_LATER` (6) pictures later, its sound with it, and
  maps with `DO_NOT_WAIT`. One that is not there is a counted miss (`preview_misses`, the
  rate-limited WARN), its sound still offered. A failed draw never fails
  the ring's copy; it is tried again when a preview is opened again.
- A picture that fades on its own (a presentation item, #376, #392) is
  darkened here, on its small bytes: the slot holds it at full level and the
  frame carries the gain (`SmallPictures::hand_on`, #279 P5).
- The samples are the nearest ones with `letterbox_nv12_into`'s integer
  arithmetic (`small::reference` is the exact model, compared byte for byte
  on WARP in `sp-gpu/tests/ring.rs`).

## chrome-channel E2E note (#178 Round 2)

H.264/AAC are ABSENT from Playwright's bundled Chromium, so the preview E2E runs
under a SEPARATE browser-channel project (bundled Chromium runs everything else):

- **Mock (`e2e/preview.spec.ts`, `playwright.config.ts` `chrome` project)** —
  `channel: 'chrome'` (GitHub ubuntu runners ship google-chrome; the CI
  `frontend-e2e` job also runs `npx playwright install chrome`). The mock
  (`e2e/mock-api.mjs`) serves a canned tiny fMP4 (`e2e/fixtures/preview-fixture.mp4`,
  init + keyframe fragments, WITH an AAC track starting at pts 0.000) over the
  `preview.ws` WebSocket (a `noServer` upgrade router dispatches `/api/v1/ws` vs
  `…/preview.ws`). The spec CLICKS `preview-start` first (round 3), then asserts
  the card `<video>` reaches `readyState ≥ 3`, `currentTime` advances, it ends up
  UNMUTED (directly or via the unmute button), the stop control removes the
  `<video>`, a Playing card mounts NO `<video>` before the click, an idle card has
  no start control, and zero console errors. (#266: a PAUSED card has no start
  control either: `player-paused.spec.ts`, chromium.)
  **A project-level `testMatch`/`testIgnore` REPLACES the global one** — the
  `chromium` project must repeat the `post-deploy*` ignore alongside `preview`.
- **Post-deploy (`e2e/post-deploy-preview.spec.ts`, `post-deploy.config.ts` `edge`
  project)** — `channel: 'msedge'` (Edge is always present on the Windows box and
  carries the codecs; the box E2E job runs `npx playwright install msedge`). It
  does NOT drive OBS at all (safest for the shared live wall). It reads the
  program state (`e2e/program-state.ts`, #184) and EXPLICITLY selects the
  on-program card: a regular playlist when one is on program, else the Dabing
  card after starting its ready dub (see `post-deploy-program-state.md`). On
  that card it CLICKS `preview-start`, asserts the real box-encoded
  `<video>` reaches `readyState ≥ 3`, `currentTime` advances, AND
  `webkitAudioDecodedByteCount` GROWS (the round-3 audio-track regression guard),
  then clicks stop so no encoder child is left running.

## Diagnosing a stuck preview (`readyState 1`, empty `buffered`) on the box

The init (`ftyp`+`moov`) reaching the browser while NO media fragment plays is
almost always an EMPTY track in the muxed fMP4 (MSE `buffered` is the track
intersection). Capture + inspect OUTSIDE SongPlayer:
- Capture the WS to a file (a tiny node/wscat client, or tee the child's stdout)
  and `ffprobe -show_packets <file>` — count audio vs video packets. Zero of
  either track = the empty-track bug.
- `ffprobe -show_packets -select_streams a` for the audio packet count; per-`moof`
  `traf` count must be **2** (one per track) — a single `traf` per `moof` while the
  `moov` declares two tracks is the audio-less stream.
- Reproduce with the BOX'S OWN ffmpeg binary fed the exact production args over
  TCP — the box build can differ from dev1's (the round-3 root cause: the box
  build muxed 0 audio packets only when the PCM input was `-use_wallclock_as_timestamps`).

## #184 round F — remote-uplink lag budget + the lag beacon

The owner watches the preview over the internet, and it sat ~30 s behind the
wall (every ratio/fader/seek looked 30 s late because the PICTURE was late, not
the control). Two independent defects + a missing diagnostic, all in this file's
area. Do NOT regress them:

- **`RELAY_CAPACITY = 4` fragments (2 s), NOT 64 (32 s)** (`preview_stream.rs`).
  64 × `-frag_duration 500000` = a 32-s per-viewer backlog: a viewer on a link
  slower than the stream filled it and sat a full 32 s behind FOREVER (the
  broadcast relay drops the OLDEST fragments, so the buffered end WAS the stale
  data — the shim's live-edge chase can't help, `behind` stays ~0). At 4 the slow
  viewer drops fragments and resyncs on the next keyframe fragment — choppy but
  LIVE. Never raise it back without a lag-budget reason.
- **Encoder fits ~1 Mb/s** (`preview_encoder.rs::build_ffmpeg_args`): `-b:v 500k
  -maxrate 500k -bufsize 500k` + `-b:a 64k` ≈ 0.6 Mb/s (was `1200k` + `128k` ≈
  1.35 Mb/s, which did not fit and made the remote back-pressure). 640×360 @ 25
  fps stays — it is a monitor, not a viewing screen. `-maxrate/-bufsize = the
  bitrate` bounds the keyframe overshoot so a GOP can't burst the link.
- **The "exactly two fragments per second" invariant is load-bearing.** Under
  `-r 25 -g 25 -frag_duration 500000` every GOP is 1 s and every media fragment
  is 0.5 s, so `FragmentRelay::produced_ms()` = `(fragments since Init) × 500`
  is the media time produced. If you change `-r` / `-g` / `-frag_duration`, the
  `FRAGMENT_MS = 500` constant in `fmp4_relay.rs` AND the beacon math break —
  change them together. The counter resets on `Init` (a new child restarts the
  media timeline), increments per `Fragment`.
- **The lag beacon** (`api/preview.rs::handle_preview_ws`): a 1 Hz `select!` arm
  (next to the ping arm — both inside the `mutants::skip`-excluded fn) sends the
  text frame `{"produced_ms":N}` (`beacon_frame`, a pure tested helper). The MSE
  shim (`preview_player.js`) branches on `typeof ev.data`: a STRING is the beacon
  (`JSON.parse`, non-JSON ignored — never a console error), BINARY is a fragment.
  It computes `lag_s = produced_ms/1000 − buffered_end` each pump tick and reports
  it through the `onLag` callback → `preview_video.rs` (`on_lag` prop, the wasm
  `Closure` held beside the player) → `player.rs` renders
  `<span data-testid="preview-lag">náhľad mešká N s</span>` ONLY at lag ≥ 3 s. The
  ≥ 3 s threshold + whole-second rounding is the pure `sp_core::preview_lag::
  preview_lag_display` (WASM-safe → workspace-tested + mutation-gated; sp-ui has
  no unit-test job — never inline a threshold/rounding constant in sp-ui).
- **Mock lag knob** (`e2e/mock-api.mjs` `previewWss`): sends the same beacon
  (`fragments sent × 500`) and honours `?lag_ms=<N>` on the upgrade url. The
  production `preview.ws` url stays unchanged — the shim forwards `lag_ms` ONLY
  when it is present in the PAGE's own `location.search`, and the E2E navigates
  with `/?lag_ms=30000`. The throttled box proof is
  `post-deploy-preview.spec.ts` (edge/msedge — Chromium codecs + CDP
  `Network.emulateNetworkConditions`), following `post-deploy-dabing.spec.ts` to
  drive the off-program Dabing dub for the `mixer-preset-original` dub-mix check.
- **The throttled box test is a BOUNDED, early-exit `expect.poll` — NEVER a fixed
  soak.** `post-deploy.config.ts` runs on the GATING post-deploy path (ci.yml
  `exit 1` on failure), and the repo forbids sleep-dominated gating CI ("no
  sleep-based CI jobs; a soak window goes to cron", the `ci-discipline` skill). Proving "the media
  reaches `t0 + 15 s` within ~25 s wall" distinguishes the fix (tracks real time)
  from the bug (plateaued ~33 s behind) WITHOUT a `waitForTimeout(60_000)`. The
  full 60 s throttled soak is a MANUAL box verification (`probe-preview-throttled.mjs
  1000 100 150`), not a gating spec — do not re-add a fixed multi-second
  `waitForTimeout` to any post-deploy spec.

## #184 round G — transport lag: ping/pong RTT + dropping a backlog

The owner's fader → audible change took ~70 s through the tunnel. The
control path was fine; the PREVIEW TRANSPORT was the lag. On the public URL the
preview WS goes box → `cloudflared` (http2/TCP) → Cloudflare edge → back into the
same LAN. When the tunnel dips below the stream rate the backlog builds INSIDE
the tunnel, where every round-F guard is blind: `socket.send` on the box never
blocks (so the broadcast `Lagged` drop never fires), the live-edge chase measures
a `buffered.end` that is itself stale, and the lag beacon rides the same backlog
(`produced − buffered_end ≈ 0`, no badge). Do NOT regress:

- **Application-level ping/pong (the only JS-visible round trip — browsers hide
  WS control-frame pings).** From the FIRST binary frame (the init segment) the
  shim sends `{"ping": performance.now()}` every `PING_INTERVAL_MS = 1000`; the
  server's existing `socket.recv()` arm answers at once on the SAME socket with
  `{"pong": <same>}` (`api/preview.rs::pong_frame`, pure + tested; the number is
  echoed as its RAW JSON text via serde_json `raw_value` — default float parsing
  is not round-trip exact). The pong queues behind exactly the backlog the media
  is in, so `rtt = now − pong` is the real transport lag; both stamps are the
  browser's own (no clock skew). Pinging starts at the init, not at socket open:
  the server sends the init only after the encoder child produced one (a cold
  start / the libx264 fallback takes seconds) and answers pings only in its
  post-init loop — a slow start must never read as transport lag.
- **ONE lag number** (`previewLagS`, exported pure): `onLag` reports the WORST of
  the round-F beacon lag, the LAST rtt, and how long the oldest unanswered ping
  has waited (a backlog is at least that deep — the badge shows before any pong
  is back). Reported each pump tick from `_reportLag`, independent of a buffered
  range. The ≥ 3 s display threshold stays `sp_core::preview_lag_display`.
- **The reconnect rule** (`shouldReconnect`, exported pure, table-tested in
  `e2e/preview.spec.ts` node-side): reconnect when the last 2 rtts both exceed
  `RTT_RECONNECT_MS = 3000`, or a ping has waited > `NO_PONG_RECONNECT_MS = 5000`,
  or the socket is LOST (`socketLost` — it closed on its own, e.g. a server
  restart / relay close, or delivered no init within `INIT_TIMEOUT_MS = 12000`;
  the server itself gives up on the init after ~10 s), and never within the
  reconnect backoff of the last reconnect (round G2: 12 s → 24 s → 48 s, cap
  60 s — was a fixed `MIN_RECONNECT_GAP_MS = 10000`; a server that is down is
  never hammered). "No pong for 5 s" is measured from the
  oldest UNANSWERED ping, never from the last pong — a background tab whose
  timers are throttled to one tick a minute would otherwise read "no pong for
  60 s" and reconnect for nothing. The 1 Hz health/ping timer runs for each
  socket's whole life (started in `_connect`); it only SENDS pings after the init.
- **`_reconnect()`** closes the old socket (`onmessage`/`onerror`/`onclose`
  nulled first, so a late frame or close from it is ignored), clears the append
  queue, sets `_needResync`, reports lag 0, and re-opens through the ONE connect
  path `_connect(path)` — a new WebSocket is a new tunnel stream at the live
  edge; the old backlog is discarded. The encoder child survives (the new viewer
  subscribes well inside `VIEWER_TTL`). `_needResync` is consumed right before
  the next queued frame is appended — after a reconnect that is the new socket's
  INIT segment, so the old media plays until the new socket delivers, then the
  picture holds its last frame until the first new fragment (~0.5 s). The clear
  sets `_snapToStart`: the next `_maintain` with media buffered puts the playhead
  on the FIRST new sample unconditionally (a reconnect can land on a restarted
  media timeline — a new encoder child starts at 0 — behind the old playhead);
  never while the clearing `remove()` is still pending (`sb.updating`), when
  `buffered` still shows the OLD range.
- **Encoder respawn closes the relay.** A child that had STREAMED and died
  with viewers present is respawned AND its relay closed. The viewers hold the
  old child's init, and the new init is only cached, never sent to them, so
  they would freeze on a restarted timeline while their pings are still
  answered. Closing makes each socket close, and the shim's `socketLost` rule
  reconnects it onto the new init. A child that died with NO init does not
  close (its viewers are still in `wait_for_init`).
  - Since #184 the rule lives in the pure, Linux-tested
    `StreamShared::end_stopped_stream`, keyed on "the relay still caches an
    init". It runs for every way a child stops (or `give_up`'s
    unconditional close does, see the #184 section above), not only this
    one.
- **Server log (`api/preview.rs`)**: every viewer session logs INFO on connect
  (init sent) and on disconnect with `secs` + `pongs` answered — a viewer the
  shim keeps reconnecting on a slow link shows up in the box log as a stream of
  ~10-s sessions (the shim itself may not log).
- **Mock seams** (`e2e/mock-api.mjs`): the shim forwards `?pong_delay_ms=<N>`
  from the PAGE url onto the preview WS (like `lag_ms`); the mock then delivers
  every post-init frame — fragments, beacon AND pong — N ms late (a tunnel
  backlog) on EVERY socket. The mock always echoes `{"ping":N}` → `{"pong":N}`.
  For "the first socket is bad, the reconnected one is healthy", the one-shot
  `POST /__mock/preview-fault {delay_ms?, close_after_frags?, hold_init?}`
  applies to the NEXT preview connection only; round G2 adds
  `{sequence: [fault, …]}` — one fault per next connection, in order (`{}` in
  the list = a healthy socket). `{}` clears any pending fault(s); always clear
  it in `finally`.
  `preview.spec.ts` proves: `pong_delay_ms=6000` → the badge shows on the first
  socket and a second socket opens within ~15 s (the no-pong rule); a 4 s
  one-shot backlog → reconnect via the rtt rule (no ping can wait > 5 s), the
  video plays again and the badge clears; a server-closed first socket → a
  second socket and the video plays again; no knob → ONE socket, no badge and
  ≥ 15 ping/pong pairs over 20 s.

## #184 — per-deploy pause/seek latency proof of the owner's path

`post-deploy-preview.spec.ts` (edge/msedge, off-program Dabing output) re-proves
the owner's actual complaint path every deploy, with all timings PRINTED:

- **Pause freezes the preview.** Clicking the Player's `player-playpause` posts
  `/pause`, which stops the pipeline decode → the video feeder writes nothing
  (#221 A1) → the encoder starves → the WS stops → the `<video>` drains its
  (≤ 2 s) buffer and freezes pixel-exact. A repeated picture would breathe
  (re-encoded) and fail the hash; a wall-clock-stamped video made the picture
  outlive the pause by seconds after a UTC step (6.10.2026, the #221 section). The proof taps the
  DECODED output directly, not the toggle text: a small offscreen-canvas
  frame-hash must go STABLE (last change within 3 s of pause, then held ≥ 2 s),
  AND a Web Audio `AnalyserNode` RMS tap on the `<video>` must drop below a quiet
  floor within 3 s (a logged audible baseline first proves the tap works). The
  `<video>` is MSE (same-origin blob), so drawing it to a canvas does NOT taint
  it — `getImageData` works; `createMediaElementSource` reads real samples.
- **A real seek lands on the target.** A `page.mouse` drag on `player-seek`
  (~+60 s) must land the bar on the committed target (the #184 pending display
  hold shows it immediately) and never drop below the pre-drag value after the
  commit. The BACKEND fast-forward is proven WITHOUT a position endpoint (none
  exists — position is WS-pushed): the bar can only EXCEED the target once the
  pending hold releases to the real live WS-fed position, so "the bar passes the
  target" is the honest backend proof (a failed seek lets the 5 s hold expire and
  the bar drops back to the stale position, never exceeding the target).
- Bounded, early-exit `expect.poll`s only (the no-soak rule above). The 2 s
  frame-hash stability window is a measurement, not a soak — it early-exits the
  moment a ≥ 2 s stable run is confirmed.

## #206 — never assert on ONE live-audio sample; control the moment + content

**The preview is 64 kb/s AAC (`preview_encoder.rs`, round F) — it carries NO
usable energy above ~12 kHz.** A "12–16 kHz band drops when the original voice
leaves" assertion read the analyser floor both times (−184 / −172 dB, random
sign) on the box. Assert a full-band RMS level change instead, and remove BOTH
voices (the original via the control under test, the dub via the API) so the
compare is speech vs the instrumental bed, not two overlapping speech tracks.

The post-deploy suite reads real audio off the preview `<video>` (RMS on the
`<video>` element, or a 12–16 kHz band via `captureStream`). Two assertions
sampled ONE moment of live content and went red on audio LUCK — 3 red E2E jobs
on 22.9.2026, same code passing and failing alternately, the deploy green each
time. The discipline, for EVERY audio assertion (`e2e/post-deploy-preview.spec.ts`,
`e2e/post-deploy-dabing.spec.ts`, and any new one):

- **Own the session + poll until AUDIBLE — never a fixed wait for "audio is
  present".** A viewer that joins a running encoder session right after a song
  restart (`switching to new song`) gets silence for its first seconds (RMS
  ~0): the paced fills and the encoder's `AudioHold` pad (the #192 emitter
  that first padded it is deleted, #221 lane 3). Sample RMS on a bounded loop until it reads above the
  floor for a STREAK of N samples (`audibleStreak` in `e2e/audio-helpers.mjs`),
  then take the baseline; fail with the observed max if never audible — that is a
  real defect, not a race. The per-sample wait is only spacing; the streak is the
  synchronisation.
- **Average a band over a window — one snapshot never decides the sign.** A
  single `getFloatFrequencyData` is content luck; take N samples over ~2 s and
  average them (`averageDb` drops non-finite bins so a codec-less runner reads
  null, not NaN).
- **Content-match a before/after compare by SEEKING to the same position.**
  Comparing the band "before" and "~5 s after" a mixer change measures two
  DIFFERENT moments of live content (post-G0 a dub has stems, so vokály=0 leaves
  instrumental+dub, not dub-only). Instead: seek to a fixed T, play ~1 s past it,
  measure; make the change; assert the API shows it landed (`GET /api/v1/mix`
  `dub.vokaly === 0`); seek to the SAME T, measure again; assert the drop on the
  SAME audio. Position is WS-pushed onto `player-seek` (no position endpoint), so
  after an API seek wait two-phase: the position drops to ~T (a backward seek
  landed), THEN advances to T + 1 s — never a stale read, never a blind timeout.
- The pure decision helpers (`audibleStreak`, `averageDb`) live in
  `e2e/audio-helpers.mjs` and are unit-tested on ubuntu in `frontend.spec.ts`
  (mock-free), so the determinism is proven without the box.

## #184 round G2 — the preview audio is kept on the elapsed (monotonic) time BOTH ways; the owner's path is the acceptance

The owner heard a fader change ~70 s late and the preview then froze into a
reconnect loop — reproduced on LAN in a real browser (#184 comment 5802408328),
so round G's transport-only diagnosis was wrong. The root cause was the audio
feeder's timing model. Do NOT regress:

- **Two timelines.** The encoder's VIDEO input was wall-clock stamped then
  (`-use_wallclock_as_timestamps`; since #221 it counts 25 fps of the
  monotonic clock); its PCM AUDIO input is SAMPLE-COUNT timed
  (round 3: the box ffmpeg muxes zero audio packets when PCM is wall-stamped —
  never change that). So preview A/V stays in sync only while the audio WRITTEN
  so far equals the time elapsed. Anything that makes the two diverge
  shifts the audio against the picture for the child's whole life.
- **Why add-only gap fill accumulated lag.** The decode-seam blocks
  (`StreamTap::offer_audio`, bounded channel of 48) arrive late on a loaded box
  and then in a catch-up BURST. The old `gap_fill_samples` padded silence during
  the late phase and then APPENDED the burst behind that silence — every hiccup
  moved the audio permanently later (tens of seconds after a few minutes). It
  also wrote nothing while no block arrived (the fill ran only inside the
  `Ok(block)` arm), so ffmpeg — which interleaves by timestamp — waited for audio,
  emitted no fragments, the WS dropped the idle client, and the browser looped.
- **The aligner (`preview_stream.rs`, pure + unit-tested + mutation-gated).**
  (Round G3 keeps `align_block` / `align_timeout` / `block_tail_range` but
  feeds them a block's ARRIVAL target instead of the dequeue-time wall — see
  "#184 round G3".)
  `wall_frames = preroll_frames + elapsed_since_feeder_start × 48` (per ms; the
  round-3 start preroll — connect gap + decode-seam lead — is kept, so
  written == wall right after it). `align_block(wall, written, block)` →
  `AlignAction { pad_frames, skip_frames }`: pad silence up to the wall when
  written < wall − `ALIGN_PAD_THRESHOLD_MS` (150); if the block would end more
  than `MAX_AHEAD_MS` (300) ahead, skip its OLDEST frames so it ends
  `ALIGN_TARGET_AHEAD_MS` (100) ahead (never negative, never more than the
  block). `align_timeout(wall, written)` pads up to the wall on every 200 ms
  receive timeout (30 ms poll since round G3), so the encoder is NEVER
  starved. Result: |written − wall| ≤ 300 ms forever (the 1000-step property test pins it). A trimmed burst loses
  audio from the PREVIEW only — the wall/NDI path never sees this code. The
  block's written part is the pure `block_tail_range(skip_frames,
  block_samples)` — whole frames only (a lone trailing sample would swap L/R
  for the rest of the child); the feeder's frames ↔ interleaved-samples
  arithmetic lives there, not in the `mutants::skip` glue.
- **The feeder logs its alignment** at INFO every 10 s:
  `preview-afeed: ahead_ms=<written−wall> padded_ms=<cum> skipped_ms=<cum>` —
  on the box this is the first thing to read when preview audio is late/early.
  A steadily growing `skipped_ms` means the decode seam keeps bursting (a
  loaded box), which is now harmless; a large |ahead_ms| would be a regression.
- **Browser reconnect backoff (`preview_player.js`).** Reconnects back off
  `reconnectGapMs(reconnectsWithoutMedia)` = 12 s → 24 s → 48 s, cap 60 s
  (`RECONNECT_BACKOFF_BASE_MS` / `_MAX_MS`); the count resets when a socket
  delivers its first MEDIA fragment (the binary frame after its init).
  `socketLost` is a pure exported rule: waiting for the first init inside
  `INIT_TIMEOUT_MS` (12 s) is never "lost" and never lag. A replaced socket that
  is still CONNECTING is closed on `open` (`closeQuietly`) — `close()` on a
  CONNECTING socket logs "WebSocket is closed before the connection is
  established", which the owner's console showed every 12 s. Table tests in
  `e2e/preview.spec.ts` (node-side), plus a mock behaviour test that pins the
  counter WIRING: `/__mock/preview-fault {sequence:[…]}` queues one fault per
  next connection, and five sockets (hold_init, hold_init, init-then-close,
  init+2 fragments-then-close, healthy) must open 12 s, 12 s, 24 s, 12 s apart
  (an init alone does not reset the backoff; a media fragment does).
- **The owner's path is the ACCEPTANCE for every preview / mixer change**
  (owner ROZHODNUTÉ 2026-09-23: "akceptácia každého ďalšieho kola =
  post-deploy Playwright test na SKUTOČNOM boxe cestou ownera", not a mock).
  `e2e/post-deploy-owner-path.spec.ts` (`edge` project — it listens to the
  preview audio, bundled Chromium has no H.264/AAC; viewport 1600×1000 — the
  default hides the vertical faders): dashboard → the Dabing playlist row
  (`playlist-picker-item[data-playlist-id]`) → ▶ the ready dub (video 344 when
  ready) → "▶ Živý náhľad" → Web Audio RMS on the preview `<video>` → (a)
  audible (> −50 dBFS) within 10 s; (b) real-mouse drag vokály + podklad +
  dabing to 0 → < −60 dBFS within 4 s of the last PATCH (PATCH times from
  `page.on('request')`); (c) vokály back up → audible within 4 s; (d) 180 s,
  one sample per 500 ms: never silent > 5 s and ≤ 1 extra `preview.ws`
  (`page.on('websocket')`); (e) `.lyr-current` inside `.lyrics-view-scroll` at
  every sample; (f) zero console errors. Decisions need a STREAK of samples
  (`quietStreak` / `audibleStreak`, #206 discipline); `longestSilentRunMs`
  counts a missing read as silent. The 180 s window is the owner-ruled
  acceptance MEASUREMENT (every sample asserted, fail on the first violation),
  not a sleep-soak — it is the one sanctioned exception to the no-soak rule
  above; do not add other fixed soaks. The soak runs with vokály, podklad AND
  dabing dragged back up (the ready dub is mostly speech — a pause on a thin bed
  must not read as a frozen preview). It never touches OBS scenes; `afterEach`
  (runs even when the body timed out — a body `finally` does not) restores the
  dub memory exactly as found (all three faders, read before the clicks — never
  a fixed value: a fixed vokály 1 made every deploy play the original voice under
  the dub, 7.10.2026), stops the preview, pauses the Dabing output, and then
  asserts (f) as the last assertion. Every post-deploy spec that moves the dub
  memory restores it this way (dabing, preview, owner-path).

## #184 round G3 — the seam lead is HELD in the feeder, never parked in the socket

After G2 the box still heard a fader change in the preview ~10-12 s late
(`post-deploy-owner-path.spec.ts` (b) red, the G2 log read `ahead_ms=0`). Round
G3 MEASURED it locally before touching code — `scripts/preview_latency_repro.py`
runs the exact `build_ffmpeg_args` (libx264) command over two loopback TCP
inputs with a synthetic seam (NV12 30 fps + f32 stereo, the same bounded
drop-on-full channels), a 1:1 port of the feeder, and a tone that turns to
silence at wall T; it reports when the silence reaches the fMP4 output
(fragment arrival − T; by design ≈ the 1.5 s lead + ~0.4 s encoder):

Each cell: **emit** = fragment carrying the silence arrives − T; **shift** =
silence media time − the video media time of T (A/V placement; design = the
1.5 s lead). Socket sizes are the REQUESTED `--sndbuf` / ffmpeg
`recv_buffer_size` (Linux doubles both).

| variant (lead 1500 ms, T = 25 s of 40) | G2 feeder (0.65.0-dev.15) | G3 feeder (hold + snap) |
|---|---|---|
| ffmpeg 6.1.1, OS-default socket (2.6 MB effective SO_SNDBUF) | emit 2.04, shift 1.52 | emit 2.04, shift 1.53 |
| ffmpeg N-126782 (BtbN, the box's family), default socket | emit 1.90, shift 1.51 | emit 1.90, shift 1.53 |
| N-126782, 64 KB / 64 KB (≈ Windows loopback defaults) | emit 2.41, shift 2.07; channel 0-48 deep; padded 8.1 s + skipped 6.9 s | emit 1.90, shift 1.53; channel empty; nothing skipped |
| N-126782, 16 KB / 16 KB | **silence not out in the 15 s after T**; channel 29-48, 1121 blocks dropped; a 60 s run with T = 20 s: **emit 36.4, shift 36.1** | emit 1.90, shift 1.53 |
| N-126782, 128 KB / 256 KB | emit 1.90, shift 1.51 | emit 1.90, shift 1.53 |
| N-126782, 256 KB / 512 KB | emit 1.90, shift 1.51 | emit 1.90, shift 1.53 |
| 64 KB / 64 KB + seam stall 700 ms every 3 s + nice-19 child + 3 CPU hogs | emit 2.19, shift 1.93; channel 0-48; padded 22.6 s + skipped 8.8 s | emit 1.97, shift 1.77 (the burst band, see below); channel empty at every sample; padded 6.1 s + skipped 4.3 s |

(Linux dev1; the box is Windows with ffmpeg N-123867 — the socket-size variants
emulate its loopback buffers. The G2 64 KB row is a snapshot: its shift swings
with the channel depth at the moment of the change. The G3 column is the final
feeder (hold + snap + 30 ms poll); before the snap the G3 shift read 1.38-1.57 s.)

**The mechanism.** The seam audio LEADS the video by `lead_ms` (1500 ms,
`AUDIO_LOOKAHEAD_MS`, on the SDK-clocked path measured here; 210 ms on the
paced path, the only one since #221 lane 3). G2 put that lead INTO the encoder's audio input (a
lead-long silence preroll, then each block the moment it arrived). ffmpeg
consumes audio only in step with its video, so ~1.5 s ≈ 576 KB of PCM
had to sit in flight — our send buffer + ffmpeg's receive buffer + its input
queue. Linux's multi-MB loopback buffers hold it (so nothing reproduced with
defaults); Windows-sized ones do not: `write_all` blocks, the feeder stops
draining the crossbeam channel, the channel fills to 48 blocks and STAYS full
(the seam drops the NEWEST, the channel keeps the OLDEST), and the aligner — which
placed a block by when it was DEQUEUED — pads silence to the wall and then writes
a block that already waited 48 iterations. `ahead_ms` reads 0 while the content
is seconds stale. Pause is a different path (the decode stops, the encoder
starves — still so since #221 A1 — the MSE buffer drains in ~2-3.75 s) — it
never exercises this queue.

**The rule (do NOT regress):**

- **Never park the lead in the socket.** `preview_audio_hold.rs::AudioHold`
  (pure, Linux-tested, mutation-gated) holds each block and writes it
  `lead − AUDIO_WRITE_AHEAD_MS` (1500 − 200 = 1300 ms) after it ARRIVED; the
  preroll is `audio_preroll_samples(gap, 0)`. The socket carries only the
  write-ahead (~77 KB + one seam block in steady state; + the 300 ms band right
  after a seam burst), so its buffer size is irrelevant.
  The write-ahead is capped at the lead (with the paced 210 ms lead the
  200 ms write-ahead applies: a block is written 10 ms after it arrived).
- **Place a block by its ARRIVAL, never by its dequeue.** `offer_audio` stamps
  `AudioBlock { arrival, samples }` (only with a viewer, after the one-load
  fast path); `take_writes` aligns each due block against
  `block_target(arrival) = base + (arrival + lead) × 48` with the G2
  `align_block` (pad when > 150 ms behind, trim when it would end > 300 ms past —
  a block that waited > 300 ms is trimmed, never appended late), then
  `align_timeout` pads up to `position_at(now) = base + (now + write_ahead) × 48`
  (encoder never starved; the feeder polls every 30 ms — `AFEED_POLL_US`,
  test-pinned under write-ahead − pad threshold minus a 15.6 ms Windows timer
  slack — so the written audio stays ahead of the video).
  `position_at(due_us(a)) == block_target(a)` by
  construction.
- **After SILENCE a block snaps onto its exact target** (`SNAP_TOLERANCE_MS` =
  10: more than 10 ms short → exactly that much silence first). The G2 150 ms
  pad threshold only exists so seam jitter never opens a gap BETWEEN contiguous
  blocks; applied at the stream start it let the whole preview start up to
  150 ms early and stay there (review finding: shift 1.38-1.57 s before the
  snap, 1.53 s after). Every pad (also mid-stream) resets `contiguous`, so
  the block after ANY silence snaps. Between contiguous blocks the G2 band
  stays — so after a seam catch-up BURST the audio can run up to ~300 ms late
  (and after content genuinely missing without a burst, up to ~150 ms early)
  until the next silence (the stall row: shift 1.77; the snap does not change
  it). A tight ARRIVAL-based band would trim real audio: the seam stamps each
  decoder packet (FLAC 85-96 ms) with its video frame's arrival, so a block's
  start jitters by up to a packet. The jitter-safe fix is a WINDOWED minimum
  (all blocks in ≥ 500 ms late/early by > ~100 ms → drop/pad that much) — not
  built blind: it is warranted only if the box's afeed log shows bursts (a
  growing `skipped_ms` / `queued`) — the #184 G3 post-deploy check reads it.
- `MAX_HELD_BLOCKS = 512` is a safety cap only (a normal hold is ~15-80 seam
  blocks, by packet size); overflow drops the OLDEST held block (`dropped`).
- The feeder glue (`preview_encoder.rs::spawn_audio_feeder` / `write_audio`,
  `mutants::skip`) only moves bytes: it waits `hold.wait_us(now, 30 ms)`, pushes
  every received block, and executes `take_writes`. It logs at start
  `preview-afeed: start … lead_ms write_ahead_ms preroll_ms` and every 10 s
  `preview-afeed: ahead_ms padded_ms skipped_ms held_ms queued dropped` — on the box
  `queued` (the crossbeam channel depth) must stay ~0 and `held_ms` ≈ 1300; a
  `queued` near 48 or a steadily growing `padded_ms` while audio is present is
  THE G3 regression (the socket cannot take what we write).
- **Latency budget after G3:** fader → preview audio ≈ lead 1.5 s (inherent — the
  WALL hears it 1.5 s later too) + encoder/fragment ~0.4-0.5 s + transport +
  the MSE playhead's distance to the live edge (≤ `LIVE_EDGE_MAX_S` = 2 s; the
  box's pause→silent 2-3.75 s is this part). The owner-path acceptance (b) is
  ≤ 4 s after the last PATCH — only the browser part is left to squeeze if the
  box measures above it.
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

