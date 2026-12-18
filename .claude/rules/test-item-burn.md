---
paths:
  - "crates/sp-server/src/playback/program_burn*.rs"
  - "crates/sp-server/src/playback/program_item*.rs"
  - "crates/sp-server/src/playback/program_output_tests_burn.rs"
  - "crates/sp-server/src/playback/program_output_ndi*.rs"
  - "crates/sp-server/src/playback/handle_pipeline_event_tests_item.rs"
  - "crates/sp-server/src/test_item*.rs"
  - "crates/sp-server/src/api/test_item*.rs"
  - "crates/sp-server/src/api/program_tests_burn.rs"
  - "e2e/post-deploy-test-item.spec.ts"
  - "scripts/wall_clip.py"
  - "scripts/wall_frames.py"
  - "scripts/wall_locate.py"
  - "scripts/wall_analysis.py"
  - "scripts/wall_spout.py"
  - "scripts/wall_spans.py"
  - "scripts/tests/test_wall_clip.py"
  - "scripts/tests/test_wall_*.py"
  - "scripts/tests/wall_fakes.py"
  - "e2e/wall-frames-gate*.ts"
  - "e2e/wall-bridge-gate*.ts"
  - "e2e/post-deploy-wall-frames.spec.ts"
---

# The SP-program burn 911014, the on-air item, the local test item (#228)

camera-box measures the CG segments (SongPlayer → cg OBS → strih → stream →
YouTube) with SongPlayer's origin burn and its own measurement clip. Design
record: #228 comment 6091235661. Parts "the A/V gate waits for the probe's
audio" and "SongPlayer holds the rig lease" stay parked on camera-box.

## The burn (`playback/program_burn.rs`, pure)

- Payload = #151's: `P{run}.{frame}.{gen_ts_ns}.{crc32}`, CRC-32/ISO-HDLC of
  the dotted body (#151's fixture `eval/fixtures/burn/sp-burn-1080p.txt` is
  pinned). `{frame}` = the on-air item's frame index from its frame 0 on the
  30 fps grid, `{gen_ts_ns}` = the boundary's WIRE stamp × 100.
- **Its place is NOT #151's.** #151's bottom-right `(1578, 738, 302, 302)` IS
  camera-box's `BurnSlot::BottomRight` (`src/burn_regions.rs`; the five
  slots fill the bottom band), and the clip's two QR images sit in the top
  band (`[147, 813)` / `[1107, 1773)` × `[24, 690)`, measured on its frame
  1800). So: TOP-RIGHT, a fixed version 3 QR at level M (every payload fits,
  the longest is 48 characters), 29 modules + a 4-module quiet zone = 37,
  one module = height / 270 (4 px on 1080), 3 modules of margin:
  `(1760, 12, 148, 148)`, dark modules from x 1776 (right of the clip's right
  QR image). Only its light quiet zone overlaps the clip's white quiet zone
  (13 px, light on light). Tell camera-box when this moves: its decoder
  finds 911014 by a top-right crop (no slot for it in `burn_regions.rs`).
- The paint: luma 16 / 235, chroma 128, nothing outside the square, into a
  COPY: the source's own picture is what `SP-program-MAX` and the Spout FHD
  sender draw, and the read-back picture is the feed's — they never carry
  it.
- #388: NDI `SP-program` is UYVA from BOTH sources (the CPU canvas and,
  #279 P1b, the GPU readback): the UYVY plane (`U Y0 V Y1` per pixel pair,
  rows of `width · 2` bytes), then the alpha plane (`width` bytes a row).
  `ProgramOutput::burn` (`program_output_ndi.rs`) burns every boundary
  that shows an item frame with `burned_uyva(video, width, height, frame,
  gen_ts_ns)`: the same `geometry` and modules, into a COPY
  (`paint_uyva` = `paint_uyvy` on the UYVY plane — the luma bytes of the
  square by module, 16 / 235; the U and V of every pair the square covers
  128, at a 1 px module the pair its odd edge ends in too — and alpha 255
  over the square, so the burn reads even over a pillarbox's transparent
  bar: it sits top-right). On the canvas the burn is painted after the
  UYVA conversion. From the GPU it goes out with the boundary it shows:
  its item frame and wire stamp travel with the held pair, one slot late.
  The NV12 painter (`paint` / `burned`) and `burned_uyvy` are deleted.
- `program_burn_tests_uyvy.rs`: `paint_uyvy`'s bytes pixel by pixel, the
  UYVA square opaque and nothing else, an rqrr round trip of
  `burned_uyva`. `program_burn_tests.rs` decodes the burned UYVA picture's
  luma (every odd byte of the UYVY plane) with rqrr 0.9.3 (camera-box's
  decoder; dev-dependency WITHOUT default features, or it drags `image`
  into the lock) on white, grey and black, over alpha 0, and next to two
  clip-like QRs.

## The item on air (`playback/program_item.rs`)

- A live paced pair carries `SubmitJob::media_pts_100ns` (the pacer's 0-based
  pts, `from_paced` with `live`); every standby / fill / NDI input pair has
  `None`. A new `SubmitJob` literal needs the field (≈ 20 test sites).
- The engine marks every play's media clock (`Started` / `Seeked`
  `position_ms`, `handle_pipeline_event.rs::mark_item`), on air or not.
- The sender's `ItemTrack` (per served boundary: its source, its media pts,
  its wire stamp, the source's newest mark): media = start + pts, frame =
  `grid_frame(media)`, `started_at` = wire − media at the first frame after a
  mark or after the pts went back (a loop); another source ends the item, a
  frameless boundary (paused, fill, pre-roll) keeps it. A fade follows its
  incoming side. Marks and the publish are `try_lock`ed: the sender never
  waits. Known edge: the first frames of a resume/seek can arrive before its
  mark (the trace's race) and are numbered on the old start.
- `ProgramItem` on `ProgramBus::item()`: the burn switch (`POST
  /api/v1/program/burn {"on"}` → `{"burn_on"}`, in memory, default OFF),
  `burned_boundaries`, and `on_air_item` on `GET /api/v1/program` (+ the
  video's `youtube_id` / `title` from the store).
- Only a boundary that shows an item frame is burned: standby black, fills,
  the pre-roll and a paused picture never are.

## The test item (`test_item.rs`, `api/test_item.rs`)

- A playlist of kind `test` (free text, no migration): mode `loop`, NDI name
  `SP-test` (scene `sp-test`, pressed through the facade), one video
  `measure-v01` (`metadata_source = 'manual'`). Never synced (startup sync =
  `kind = 'youtube'`); hidden from `GET /api/v1/playlists` (dashboard,
  Program control, Live page; while on program the dashboard names it
  `#<id>`).
- **Every worker queue and its dashboard count carries
  `test_item::not_test_item!()`** (lyrics `queue_sql`, stems
  `STEM_ELIGIBLE_PRED` + `get_next_video_for_stems` + `count_stems_progress`,
  dub `get_next_dub_job`, `REPAIR_QUEUE_WHERE`, `DOWNLOAD_DUE`,
  `api/lyrics.rs::fetch_queue_counts`). A NEW queue adds it too and a row in
  `test_item_tests_queues.rs`. The column is unqualified on purpose: it reads
  the innermost `videos` (bare, `v`, or a correlated `s`). Use it through
  `concat!` (a macro, so a const can carry it).
- Import: `POST /api/v1/test-item/import {"file"}` reads `<data
  dir>/bench/<file>`, checks the pinned sha256 (`TEST_CLIP_SHA256`, a byte
  array: a 64-hex string trips the staging hook), runs ffmpeg twice into
  temp names (video `-c:v copy`; audio `-c:a flac -sample_fmt s32`, NO
  filter / `-ar` / `-ac` / gain), renames both into the split layout under
  `cache::SONG_FILES`, upserts the row, `EnsurePipeline`. `already` when the
  row records both files on disk. 400 / 404 / 422 (both hashes) / 503 / 500.
- `POST /api/v1/test-item/start` = `PlayVideo {position_ms: 0}`, `/stop` =
  Pause; `GET /api/v1/test-item` = ids, scene, clip name, sha256.

## The clip list and the wall clips (#272 lane 1)

The owner (14.10.2026): whether the wall gets every frame, in order, is
MEASURED with frame ids, never judged by eye. Design record: #272 comment
6164497836.

- **`test_item_clips.rs`: a pinned LIST** — `CLIPS` = camera-box's clip
  (`CAMERA_BOX`, the default; #228's row `measure-v01` unchanged), then
  `wall-24` / `wall-25` / `wall-30` (rows `wallclip-24/25/30`, files
  `wall-clip-v2-{fps}fps-60s.mp4`, artist `SongPlayer`, 60 s). Each is a
  ROW of the one test playlist, never a playlist of its own (a scene in the
  catalog and an idle pipeline per clip on the boxes); `not_test_item!`
  goes by the playlist's kind, so every row stays out of every queue.
  sha256s are byte arrays, like camera-box's.
- **Clip v2 keeps the rows** (20.10.2026): its song / title say v2, so its
  cache names are new and the import records each row anew (`already`
  keys on the cache names, so it never takes the v1 files for v2); the
  next start's self-heal deletes the v1 pair as a superseded duplicate
  (`scan_cache` keeps the newest pair of an id).
- `import(file, clips)` imports a file as the listed clip whose sha256 it
  has, under that clip's names; `import_listed` takes each clip from the
  bench under its OWN file name (`absent` is no error; `wrong_file` names
  the sha256 found; `failed` the error).
- Routes: `POST /start` with no body / `{}` = camera-box's clip,
  `{"clip": "<name>"}` = that clip, `400` with a fixed text for an unknown
  name (`UNKNOWN_CLIP`) or a body that does not read (`START_BODY_REFUSED`,
  unknown fields refused), `404` before its import. `/stop` pauses the test
  playlist with ANY clip imported. `/import {"file"}` as #228 (any listed
  clip; the 422 adds `expected_any`); `/import` with no body / `{}` = the
  list import: `200 {clips: [{name, file, outcome, found?, error?}]}`,
  `422` when a bench file is not its clip, `500` when one failed, `503`
  before ffmpeg. `GET` keeps every #228 field
  (camera-box's) and adds `clips: [{name, file, fps, sha256, imported}]`.
  Bodies are bytes → typed structs (`body_or_default`), never
  `serde_json::Value`.
- **Loop's memory keeps the clip started LAST**: a press of `sp-test` with
  no start plays THAT clip (before #272 it could only be camera-box's;
  whether camera-box's own protocol starts its clip first is not
  verified). So every wall run ends with `/start` + `/stop` with no body,
  which leaves camera-box's clip as the one a bare press plays.

### `scripts/wall_clip.py` (the generator, deterministic)

- **Clip v2 (20.10.2026): read under ANY zoom of the width.** v1 had one
  strip across the frame, its references at the clip's two edges; the
  operator's mapping (SNV, 18.10.2026: the clip at ~2×, only its middle
  half on the wall; his mapping is the truth, #259) put them off the wall:
  "decoded 0" on every deploy (#272 comments 6281310892, 6281626609).
- Cells of `W / 192` px (20 at 4K; a width that is a multiple of 960 is
  the 4K layout scaled). Per band 9 self-contained COPIES of the strip side
  by side, margins `W / 32`; a copy is 20 cells: 0 / 19 black, 1 / 18
  white (its own references), 2–17 the index in reflected Gray code, MSB
  first, white = 1. Two consecutive indices differ in ONE cell of each
  copy: a 2-frame blend shows one grey cell whose level is the weight.
- Any window of 40 cells holds a whole copy, so ANY quarter of the width
  (48 cells) holds one at every offset, 8 cells (161 px at 4K) to spare
  (pinned px by px).
- **A static RULER over each copy's strip**: cells 0 / 19 white, 1–18
  black, the same in every frame. The reader places a copy only by it.
  With copies side by side the strip's own references are ambiguous: the
  bit cells of 863 of the 1800 indices of a 30 fps clip also form the
  `W B B W` of a junction at a wrong phase. No strip draws 18 black cells
  between white ones (pinned for all 65 536 codes), and a ruler row fails
  the strip check (its "black" references are white).
- Per band, of its height: digits 6–30 %, ruler 40–48 %, strip 52–76 %;
  any quarter of the height holds a whole band. A strip starts half a
  ruler under its ruler; the digits end 10 % above a ruler and the next
  band's start 30 % under a strip, so no other rows pair as a ruler and its
  strip.
- The digits (`0037  25 FPS`, a 5×7 numpy font, 4 px font pixels at 4K)
  sit in each copy's bit cells, luma **80**: 40 over the background, under
  the reader's 25 % contrast floor. At v1's 200, a 4× scaled glyph pair
  read as a ruler over a strip: a false copy reading index 0. No QR:
  `qrcode` is not in CI's eval env.
- Raw yuv420p (luma 16 / 235 / background 40, chroma 128) into libx264 on
  ONE thread, `veryfast` crf 16, GOP = fps, no B-frames, BT.709 tv tags,
  plus a silent 48 kHz stereo AAC track (the import splits it as
  camera-box's), `+bitexact`, no metadata: the same ffmpeg gives the same
  bytes (dev1 regenerated the 25 fps clip byte-identical, v1 and v2). A
  changed picture = bump `CLIP_VERSION` (new file names and song names)
  and re-pin the sha256s and sizes in `test_item_clips.rs`. v2: 13 959 001
  / 14 028 769 / 15 748 924 B (24 / 25 / 30 fps; v1 was ~4.3 MB).

### `scripts/wall_frames.py` (the reader) + `wall_locate.py` + `wall_analysis.py`

`wall_locate.py` is the pure search (where the copies sit, `locate`, and
what a capture grabs, `capture_region`); `wall_frames.py` reads each
picture (`read_frame`, `read_sums`) and holds the capture glue and the CLI;
`wall_analysis.py` is the pure analysis of a run of readings (`analyse`,
the pacer's rule, the capture's timing). Run it from the repo checkout's
`scripts/` (on the box: the runner's checkout): it imports `wall_clip`,
`wall_locate`, `wall_analysis` (with `wall_spans`) and `av_sync_check`
(with its `av_sync_drift` / `av_sync_warp`).


- **Finding the copies (`locate`, v2), wherever they sit, at any scale:**
  - per row, bright vs dark at the row's LOCAL midpoint (`bright_mask`:
    the lowest / highest level ±16 of 64 blocks around, a half-row window;
    a dimmed clip beside a bright overlay still splits; a spread ≤ 25 % of
    full scale is never bright);
  - a dark run of 18 cells between two bars of ≥ ¾ cell is a candidate
    (`ruler_candidates`: left edge, cell ≥ 2 px);
  - candidates within half a cell and 5 % of a cell of a group's first are
    one copy, standing for its middle candidate (`group_candidates`: one
    row's own reading, so every sampled column lies inside the picture);
  - a copy is kept only where, at its own columns, strip rows sit right
    under ruler rows (`ruled_strips`: within the ruler's height + 2 rows),
    and it keeps those strips (`Copy.strips`): only they are ever read for
    it. Review round 1: SNV's output is made of slices, and another slice
    cut in a few rows under the strip put a second strip into the grabbed
    rows: read for every copy, a clean wall read `disagree`.
- **Reading (`read_sums`):** each copy's cells' sums per row (`cell_sums`:
  its 8 sampled columns per cell, `CELL_SAMPLES`, over the central half,
  summed, exact in uint16), in the rows of its own strips, the rows whose
  references read black / white with
  contrast > 25 % of full scale and every bit between them, a run of ≥ 3
  such rows = one strip; its core rows normalised by its own references.
  One grey cell (level 0.04–0.96) → `(i, i + 1, w)`, `w` the LATER frame's
  weight in Q8, rounded (the program's `FrameBlend` unit). Never guessed:
  `no_strip`, `multi` (≥ 2 grey cells), `non_adjacent`, `disagree` (the
  copies and bands read positions more than `SAME_PICTURE` apart: a torn
  picture).
- **A capture locates ONCE, then keeps only each picture's cell sums**
  (as v1 read at `--x-range`'s columns, which v2 deletes). `clip_copies`
  keeps the copies that read the picture as one with more than half of
  them (an overlay drawing a false copy is left out; no majority = another
  picture).
  - A recording: looked at on every `LOCATE_EVERY` (15th) picture from the
    first, and on its last, until found, at most `LOCATE_TRIES` (40) times
    (a look takes 0.1–3 s), so a clip that first shows after ~600 pictures
    (10 s at 60 fps) is not found: trim the recording. The pictures since
    the look before are read at the copies found (`no_strip` if none were).
    Nothing found → exit 4, the reason on stderr.
  - dxcam: before its timed polls (`find_clip`, ≤ `LOCATE_S` 10 s; one look
    at a whole 7680×1080 output takes ~0.6 s on dev1), on the whole output
    or in `--region` (an AREA to look in), then it grabs only the strip
    rows (± a quarter) and columns (± a cell) of the largest set of strips
    sharing rows (a copy whose strip split into two runs counts once), at
    most `MAX_COPIES` (4) copies, the middle ones (`capture_region`). Nothing found → exit 4, the reason on stderr.
  - The report's `located`: copies, `cell_px`, `region`.
- **One picture = within `SAME_PICTURE`** (8 Q8 + the 0.04 level edge):
  the program's own 8-bit blend (`nv12_mix.rs`, `(f(256 − w) + tw + 128)
  >> 8` on 16 / 235) rounds a weight near 0 or 256 to either side of the
  edge, so one picture can read grey or plain. Two boundaries are ≥ 0.8
  frames apart.
- `analyse`, per step vs `fps / 30`: slack = 8 Q8 + the larger of the
  pacer's dead band (2 ms × fps: a boundary inside it shows the plain
  frame) and the level edge; ≥ 2 grid steps = lost boundaries, off the grid
  = cadence error, back = jump back; frames no boundary showed = lost
  frames. Weights vs the pacer's rule (`genlock.md`, "BLENDED") at the grid
  phase fitted per play (a loop or a jump back starts one; median, + half
  a Q8 step for the floor), against every place the reader may read the
  weight (`readable_positions`): 25 on 30 from 0 = 0, 213, 170, 128, 85,
  42 (read 0, 213, 169, 127, 85, 42 through the program's byte blend);
  24 = 0, 204, 153, 102, 51; 30 / 15 / 50 = none. The dead band is the
  pacer's `BLEND_DEAD_BAND_100NS`, read from `pacer_blend.rs` by a test.
  Review rounds 1–2: `test_every_grid_phase_…` sweeps 512 phases per frame
  through the program's byte blend at 24 / 25 fps (and 30): clean.
- `capture.still_ms_max` / `held_ms_max` (#279 P3a's A/B,
  `scripts/wall_spans.py`, imported by `wall_analysis.capture_report`):
  the longest span with no new picture, the capture's first and last
  poll included, and the longest its own polls saw the output HOLD. An
  empty dxcam poll proves nothing new was presented, so a span holds
  but for the blind span of the picture that ended it (that picture
  can have come anywhere in it) and the acquire window of the one that
  began it (`Timing.late`: a present inside it IS that picture), and
  the capture's end holds whole but for that window (its last poll
  found nothing new). A starved capture reads a long still
  span that holds little; a hold reads in both, whatever else the take
  saw. `blind_ms_max` and `interval_ms_max` stay take-wide and between
  pictures only. Tests `test_wall_still.py`; hand mutants 37 of 37
  killed.
- `distinct_boundaries` (#279 P3a's A/B, `video-decode.md`): the distinct
  pictures the boundaries showed, numbered on across the clip's loops, a
  run within `SAME_PICTURE` of a picture shown before counted once
  (`wall_analysis.distinct_boundaries`). The program's boundaries over the
  capture (1 200 per 40 s on the grid; at a 24 / 25 fps loop seam the
  clamp shows ONE picture for two boundaries) minus it are the pictures
  the wall did not show or the capture did not see: a jump back re-shows a picture
  and adds nothing, and a capture that is dead or freezes to its end
  counts every picture it did not show. `boundaries` (one per run) counts
  every re-show again, and `lost_boundaries` sees only skips between two
  readings and counts the step out of a back as one too. A run is one
  picture within `SAME_PICTURE` of its FIRST reading, as `boundaries`
  groups it. It holds away from a loop seam: the new play's open hold
  (`loop_seams.hold_s`) repeats pictures, and a back across the seam
  reads as one more loop (the A/B's span holds no seam). Hand mutants of
  it: 27 of 33 killed. The six left are equivalent: the loop label counted
  down, scaled or subtracted (any label whose loops lie at least
  `n_frames` apart); `>=` for `>`, since positions are multiples of 1/256
  and `SAME_PICTURE` is 18.24/256; and `abs()` over a sorted difference.
  The edge is pinned: weight 238 against the plain next frame is one
  picture, 237 is two.
- **What a clean verdict means (the owner's ruling, #272 comment
  6170760353):** the wall's judder is intermittent, so a clean verdict
  covers only the span captured. A short take (a post-deploy gate of N
  seconds) is a regression check, never proof that the path is
  frame-exact; frame-ID takes meant to characterise the wall run LONG.
  `MIN_BOUNDARIES` is the floor under which a verdict cannot even be
  clean, not a length that proves anything.
- **The capture's timing is read as BRACKETS (review round 5, which
  replaced rounds 2–4's blind-span rules; round 6 gave them an error
  term):** each picture has a time and the span right before it the
  capture could not see (`blind`: dxcam, since the poll before it —
  `poll_blind`; an empty poll proves nothing new was presented; a
  recording, since the picture before it — `capture_blind`). A boundary
  was surely on screen at each of its pictures; it began after the last
  look that still showed the boundary before it and at or before its
  first picture, and ended after its own last look and at or before the
  next boundary's first picture (`held_range` → the refresh counts it can
  have had, `lo..hi`, `hi` open at a capture edge; the capture's last
  boundary is held to the capture's end only when no unreadable picture
  follows it, else to the look before them — locked, its own last picture,
  round 7). dxcam stamps a poll BEFORE its grab: a picture's content was on
  screen between that stamp and the end of its acquire (`Timing.late`,
  stamped right after dxcam's `AcquireNextFrame` through its duplicator's
  `update_frame`, else after the whole grab), so a bound "at or before the
  picture" takes the window's end (`Timing.by`) and a hidden refresh the
  span to it (round 7: a grab preempted 5–60 ms between stamp and acquire
  read a clean wall as judder). Every span between two instants is taken as short and as
  long as the instants' error and the rate's tolerance allow
  (`Timing.fewest` / `most`): each instant may be off by `error` — dxcam
  `POLL_TIME_ERROR` 0.5 ms, a recording its pts' own quantization
  (`pts_jitter`: how far its regular intervals stray from their mean — a
  1/10000 s timebase moves a 30 fps frame between 33.3 and 33.4 ms; at
  least `PTS_TIME_ERROR`) — and the wall's period is known to
  `RATE_TOLERANCE` (0.15 %: a nominal 60 for a 60/1.001 wall). Round 6
  measured why: with exact arithmetic, quantized pts and a 0.1 % rate
  mismatch read clean walls as judder. A `--locked` recording (each
  picture one wall refresh: the wall's own signal at its rate) changes
  content ON a refresh: whole periods, closed bounds. It is checked
  (`check_locked`, else exit 5): every interval a whole number of periods
  within a quarter, the rate to `RATE_TOLERANCE` (round 7: a 120 fps camera
  given `--locked` read 1699 uneven boundaries). A recorder clocked apart
  from the signal at the same nominal rate passes that check and drifts
  against the wall, read as judder: `--locked` needs a recorder clocked by
  the signal itself (a capture card on the wall's output), never an OBS or
  software recording at the nominal rate.
- **What the capture did not see excuses at most one boundary per
  refresh a boundary takes, no more.** Unseen between two boundaries
  (`unseen_refreshes`) = the unreadable pictures between them plus the
  refreshes a blind span before each picture can have hidden whole
  (`hidden_refreshes`: `ceil(longest / period) − 1`, the span as long and
  the period as short as error and tolerance allow, so an excuse errs to
  `unverified`, never to lost — round 5: a 2.02-period dxcam gap holds 3
  presents; round 6: subtracting the pts' jitter turned a slow camera's own
  skips into losses; locked: the frames missing from the gap). A step's
  excused boundaries = unseen ÷ the fewest refreshes a boundary is shown
  (60 Hz on 30: 2; 50 Hz: 1 — a boundary shown fewer is judder anyway, and
  reads lost when a gap hid it); they and the frames they could show (up
  to the last one's position, counted from the blend it follows, in the
  clip's own step) are `unverified`; the rest is lost; a cadence error is
  never excused.
- **The gate's rate:** it checks its `--refresh-hz` against the primary display's refresh
  SongPlayer measures (`refreshRateFailures`, `max.vblank_period_ns`): under Spout's jitter
  the reader's own rate check (`rate_noise`) cannot catch a wrong rate, measured.
- **Judder**: every boundary must be on screen for the refreshes the
  WALL's rate gives on the grid (`refreshes`: 60 Hz on 30 = 2; a rate the
  grid does not divide allows the two around it). `--refresh-hz` = the
  wall's own rate is REQUIRED (round 5: a rate read from a 30 fps camera
  called a juddering 60 Hz wall clean; dxcam's 1 ms polls read 58.8 Hz for
  60); a rate below the grid is refused, exit 5. A boundary is judged when
  its bracket proves it: every possible count expected (ok), or none
  (`uneven`, in the verdict — a count already too high is judder whatever
  the rest, so a stall is judder wherever it lies: inside a partly read
  boundary, at the capture's first boundary, or its last one held to the
  capture's end). An inner boundary whose bracket stays open between an
  expected and an unexpected count — the capture too coarse for the wall,
  an unreadable picture or a blind span beside it — is `unresolved`, and a
  clean verdict needs none: what the capture did not resolve could hide
  judder (round 5: a 60 fps camera on a 75 Hz wall left a 4-refresh
  boundary open; round 6: a stall of the box hid each judder from dxcam
  too). A bracket no count fits (`lo > hi`) is the capture's fault, not
  the wall's: `inconsistent`, incomplete, never judder (round 7). A
  camera's exposure lasts: one taken across a boundary change reads a
  position between the two, so in a recording (not dxcam, not `--locked`)
  a lone decoded picture between its neighbours and off the grid is
  `mixed`, unreadable (`mixed_exposures`; round 7: a 120 fps camera read
  hundreds of cadence errors on a clean wall). In practice: dxcam polling
  on time or a signal-clocked `--locked` recording prove every count; a
  camera at ≥ 2× the wall's rate with a short shutter mostly does; a camera
  at the wall's rate unlocked, or slower, mostly cannot (incomplete, never
  judder). **What dxcam sees is DWM's composition, not the wall's
  scanout**: on SNV DWM composes at 60.0000 Hz while the wall's own vblank
  is 59.979 Hz (`gpu-max.md`), so dxcam on SNV takes `--refresh-hz 60` and
  cannot see that wall's beat against the grid; a camera on the wall can
  (one boundary a refresh short or long every 1 / |refresh − 2 × 30| s, the
  reader reports it as judder because the eye sees it). Known limit: at a
  rate the grid does not divide (50 / 75 / 144 Hz) the counts accept both
  neighbours, so a one-refresh slip that keeps them in {2, 3} is not seen
  (SNV and PP run 60 Hz, where the count is exact; checking each
  boundary's start against the fitted grid would close it). Fewer new
  pictures than half the grid's slots over the capture's span = `frozen` —
  for dxcam only, whose pictures are the wall's presents (a recording keeps
  its frames whatever the wall does; a slow one is merely coarse).
- The clip LOOPS (`step_count`, `seam_steps`): the song's last boundary
  shows the clip's last frame PLAIN wherever it lies in it (no next frame
  to blend: the pacer clamps), so a step into it may be any whole number of
  grid steps that lands in that frame, and the loop's step counts the
  song's boundaries left after the one before it (from that boundary's
  LAST reading: a weight near 256 and the clamped frame read as one
  picture) plus the new play's from frame 0. A wrap is a step back to the start no further from the end than
  `WRAP_FRAMES` plus what the capture could have missed. Losses and cadence
  at the seam are judged like any step's (round 6: the old seam rules
  excused one lost boundary, and read a capture blind at the 24 / 25 fps
  clamp as a cadence error). The seam is spared only its timing — the
  song's last boundary and the new play's first may be held up to
  `SEAM_HOLD_S` longer (1 s: the new play's open; round 5: a 5 s freeze
  there read clean), never shown shorter (round 6: a 1 + 3 pair there read
  clean; the new play's second boundary is the cadence again). Known
  limit (round 7, not closed): at 24 / 25 fps, where two boundaries fall
  in the clamped last frame, the song's last run is judged against ONE
  boundary's refreshes, so a wall skipping one of the two (the new play one
  boundary early) is not seen. `loop_seams.hold_s` is the longest hold, the box's own measure
  of the loop's restart — and its weights (`loop_seams.weight_mismatches`:
  the clamped frame has none). A jump to 0 from mid-clip is a jump back.
- **Verdict**: `defects` (any loss, jump back, cadence error, weight
  mismatch, judder, a frozen wall, or no boundary) → exit 1; else
  `incomplete` — `clean` needs positive evidence: unverified steps, under
  95 % of the pictures decoded (`MIN_COVERAGE`), no refresh rate, any
  `unresolved` or `inconsistent` boundary, or fewer boundaries judged for judder than
  `--min-boundaries` (default `MIN_BOUNDARIES` 300 = 10 s on the grid:
  round 4, a 0.3 s capture of a wall losing a boundary every second read
  clean; every inner boundary is judged or unresolved, so only the
  capture's first and last boundary — judged only when held too long — and
  the seam's stay out) → exit 3, never clean;
  else `clean` → exit 0; nothing decoded → exit 4; the capture or its
  reading failed (ffmpeg, dxcam, a rate below the grid, a dxcam present
  rate that is no whole number of `--refresh-hz` refreshes, or off it by
  more than `RATE_TOLERANCE` over the whole capture — `check_present_rate`,
  on the intervals between successive pictures timed within a tenth of a
  refresh, `TIMED_SHARE`, poll gap plus acquire window — or fewer than 10
  such intervals, so the rate cannot be checked (an unchecked wrong rate
  reads as judder or losses, round 7: grabs over ~15 ms at 60 Hz, or any
  wall over 100 Hz with 1 ms polls), a `--locked` recording that is no
  recording of the wall's own signal) → exit 5 with the error on stderr; a usage error → 2
  (argparse). A broken capture never reads as a broken wall.
- Capture glue: `--video FILE --refresh-hz R [--locked] [--width W]`
  (`read_video`: `av_sync_check.gray_video_args` — the A/V gate's own
  `decode_video` command line, `-fps_mode passthrough` so every stored
  frame is read as stored, each frame's pts from `showinfo`
  (`av_sync_check.showinfo_pts`) — and the size through
  `av_sync_check.probe_video_size`: the box has no ffprobe; streamed a
  picture at a time, never the whole 4K recording; ffmpeg killed and
  reaped when a read fails) or `--dxcam OUTPUT --refresh-hz R
  [--region L,T,R,B] --seconds S` (`capture_dxcam`, Windows, the box's
  `ops\probe-venv`; a picture's time is its poll's start, when dxcam
  acquires the newest frame; `output_color="BGRA"`: no colour conversion,
  so dxcam 0.3+ never loads OpenCV — dxcam 0.0.5 imports it at module load
  whatever the colour, so the venv needs dxcam ≥ 0.3 or `opencv-python`:
  the main session checks the box): every poll timed, only each picture's
  cell sums kept (20 uint16 a row per copy, ≤ 4 copies: ~31 KB a picture at
  SNV's ~194 rows, ~75 MB a 40 s take; v2 at first kept 160 columns a copy,
  ~670 MB, review round 1; ~1.5 ms a picture on dev1, B, G and R summed in
  integers with `np.take`, review round 2) and decoded after the capture,
  an empty poll
  sleeps 1 ms (Python 3.11+ sleeps on a high-resolution timer there). `--fps` takes 24 / 25 / 30.
- Measured on dev1 (#272 comment 6164962209): every frame of the three
  clips reads back (also through `read_video`'s pts path: 1440 / 1500 /
  1800, clean); real decoded frames blended 25 on 30, cut to an SNV
  quarter band, ×4 and noised read 0, 214, 170, 127, 85, 41 (±1 Q8).
  v2 (20.10.2026): every frame of the three v2 files reads back through
  `read_video` (9 copies, 72 strips a picture); real decoded v2 frames
  blended 25 on 30 through the program's byte blend, shown at 2× across
  the middle half and a quarter of the height (bilinear), noised, read 0,
  214, 171, 128, 84, 40 at three offsets.
- The clip's song / artist go to the wall's title clip like any song's
  (nothing treats the test playlist apart there): a strip the title covers
  fails its reference check and the consensus takes the other bands; a
  picture with every visible strip covered is `no_strip`, its steps
  `unverified` (one boundary per picture), never clean. Whether a test
  item should write the wall title at all is open (a follow-up candidate
  on #272).

## The post-deploy wall frame gate (#272 lane 2, `e2e/post-deploy-wall-frames.spec.ts`)

The owner (16.10.2026, during an event with the wall juddering): no CI run
may pass while the LED wall judders. Every other gate reads SongPlayer's
own counters. The MAX gate checks the send and compose phases, and
`post-deploy-wall.spec.ts` checks Arena's display setup. Nothing read the
picture, so deploys went green over a juddering wall. Design: #272 comment
6220915104.

- **What it does (SNV only).** `post-deploy-pp.config.ts` lists its specs
  by name and does not take this one.
  - It reads `GET /api/v1/test-item`; the clips must be imported.
  - For `wall-30`, then `wall-25`: `/start {"clip"}`, then a program cut
    to the test playlist. It waits until `on_air_item.youtube_id` is
    `wallclip-30` / `wallclip-25` with `position_ms` in [3000, 15000)
    (≤ 25 s): a 40 s take from there ends before the 60 s clip's loop
    seam, whose open hold reads as a stall (CI 50334438059: the sender
    takes, ~43–83 s, read 2 stalls each on the engine).
  - #272, 18.12.2026: then TWO takes of 40 s, one after the other,
    never at once (next bullet).
    1. Arena's output, NO reader of ours: the spec waits 40 s, then reads
       wall-bridge's engine windows (`GET $SP_WALL_BRIDGE_URL/api/windows
       ?since_ms=<take start>`, default `http://127.0.0.1:8930`,
       wall-bridge#36, contract on #272 comment 7845405690) once the
       window holding the take's end is out (≤ 25 s), and judges the
       windows wholly inside the take (`e2e/wall-bridge-gate.ts`).
    2. The sender: the clip started again (`/start {"clip"}`, the same
       wait), then `scripts/wall_frames.py --fps <fps> --spout
       SP-program-MAX --refresh-hz 60`, frame-exact, `MAX_SLIPS` 3. The
       engine's windows of this take are logged, never judged: with take
       1's they show what the sender read alone does to Arena.
  - It runs on the e2e venv (`SP_AVSYNC_PYTHON`, which ci.yml also gives
    `SpoutGL==0.1.1` + `glfw==2.10.2` + `PyOpenGL==3.1.10` with numpy kept
    at its pin).
  - `afterAll` cuts back to the source it found, then `/start` + `/stop`
    with no body.
- **The verdict:** the sender's is
  `e2e/wall-frames-gate.ts::wallFramesFailures`; Arena's output is
  `e2e/wall-bridge-gate.ts::engineFailures` over `takeCounts`: fewer than
  3 whole windows = INCOMPLETE; uneven = Σ `runs[0]` + `runs[2]` (a
  picture held 1 or 3 refreshes; a 30 fps grid holds every picture 2, the
  25 fps clip too: it is blended per boundary), a slip = two uneven
  pictures, rounded up, at most `ARENA_MAX_SLIPS` = 20; a picture held ≥ 4
  refreshes (`runs[3..]`), a `drops` or a `missed_vblanks` (wall-bridge's
  own present stall) fails by name. Before the takes the wall report's
  `songplayer_clip.state` must read `running` (else the failure names what
  covers the clip). Unit tests in the mock suite (`wall-frames-gate.spec.ts`,
  `wall-bridge-gate.spec.ts`).
- **Why no reader of Arena's output (#272, 18.12.2026, A/B/A/B/A on
  wall-30, wall-bridge's counts):** with SongPlayer's two SpoutGL readers
  polling (`Arena - Screen 2` + `SP-program-MAX`) Arena's output held
  1.42–1.67 % of its pictures 1 or 3 refreshes, without them 0.40–0.62 %
  (each reader window above all three without), and wall-bridge's
  `SpoutAccessMutex` timeouts rose from 0–4k to 7–12k per 10 s. The gate
  disturbed what it judged. Whether the sender read alone disturbs Arena
  is not measured: its take's engine windows are logged for that.
- **"decoded 0" names what covers the clip** (19.10.2026: the operator's
  layers left connected after the 18.10 service — L20's NDI background,
  logos, texts — covered the strips, two CI runs red with no SongPlayer
  fault): on exit 4 the spec reads Arena's composition (read only,
  `RESOLUME_REST_URL`) and adds `Arena layers above SongPlayer's clip: L<n>
  '<clip>', …` (`coveringLayers`: every connected, not bypassed clip on a
  layer above the highest one receiving `SP-program-MAX`, Arena's Blank
  generator left out: it draws nothing). It never clears them: the
  composition is the operator's. Arena's read is tried twice, a second
  apart (a second read failed "fetch failed", CI 39345213643).
  - **"decoded 0" from 18.10.2026 was a ZOOM, not layers** (#272
    comment 6281310892): Arena shows the wall clip ~2× across the
    composition's width (the operator's mapping), so only the clip's
    middle half reached the wall and v1's reference cells were off it.
    Clip v2 (20.10.2026) reads under any zoom of the width. Look before
    blaming layers: play `wall-30`, grab output 1 once, view it
    (`diag\wall-bridge\strip_probe.ps1`), and run `wall_locate.locate`
    on it (the copies found, their cell).
  - The sender's take passes only on exit 0 with verdict `clean`, or as a
    take whose ONE defect is slips (owner, #272, 31.10.2026: at most 3 per
    40 s take, `MAX_SLIPS`; Arena's output has its own budget, above, owner
    #285 / #272 5.11.2026):
    one picture a refresh long and the next a refresh short, everything a
    clean verdict needs besides (`slipsOnly`). A run of neighbouring uneven
    boundaries counts one slip per two, rounded up, so a lone one is a slip
    (`slipCount`), an unresolved boundary counts as a slip, and a boundary
    held over one refresh more than the clip's longest even hold is a stall,
    never a slip (`maxSlipRefreshes`: wall-30 3, wall-25 and wall-24 4;
    `uneven_boundaries`: a 15 s freeze reads 1
    uneven boundary, no loss; the reader keeps `UNEVEN_BOUNDARIES_MAX` = 64 of
    them, more than the budget's 40). Their cause is not
    proven, and whether a slip shows on the wall is not verified.
  - `defects` names every counter: judder (`refreshes.uneven` of `judged`),
    jumps back, lost frames and boundaries, cadence, weights, frozen.
  - Each lost boundary is located (#272, 6.11.2026): the report's
    `lost_boundary_list` names the boundary (its run, from 0), the picture
    after the skip (`sample`) and how many were lost, and a Spout / dxcam
    take adds that picture's `utc_ms` on the capture's UTC anchors
    (`wall_frames.lost_boundary_utc`); the take's log line prints it, so a
    loss can be put on the bridge's 10 s windows and SongPlayer's trace.
  - `incomplete` (exit 3) fails as INCOMPLETE, never as judder or clean.
  - Exit 4 = the wall does not show SongPlayer's program (Arena's clip on
    another source, MAX off with the clip on MAX, the clip not on air), or
    no whole copy of the clip's strip and its ruler is in view (v2: the
    reader's stderr says `no copy of the clip's strip found`).
  - Exit 5 = the capture failed.
- **It is RED while the wall judders.** That is the point; never loosen it
  to make a deploy green.
- **Arena's output is wall-bridge's to read (owner, #272, 30.10.2026:
  the reference is Arena's output, before wall-bridge).** Since 29.10. the
  wall is a specialized display off the Windows desktop, so dxcam cannot
  see it. Until 18.12.2026 the gate read `Arena - Screen 2` itself with
  `scripts/wall_spout.py`, next to wall-bridge; that reader stays for a
  manual take only, and disturbs Arena (above).
- **A reboot with the wall TVs off leaves it unable to measure (6.11.2026).**
  The TVs are normally off (TELKY, Companion 22/0/2). Off after the grid
  formed disturbs nothing (31.10), but a boot with them off leaves panels B
  and C undetected, no grid, and Arena presenting at 59.1-59.5 Hz: the reader
  exits 5 ("not in whole 60 Hz refreshes"). After such a boot press TELKY on,
  wait for wall-bridge's acquire (~1 min), then the gate measures; TELKY off
  afterwards is fine.
- **Exit 5 at 58–59 Hz with Arena's window COVERED** (14.12.2026, #272
  comment, wall-bridge#33): cg OBS maximized over Arena's maximized window
  on the primary read 58.2–58.9 Hz on both clips while wall-bridge's
  engine counted 1801 new pictures/min (the wall was fine): the gate's own
  SpoutGL receiver starves while Arena is occluded. Before anything else
  check the foreground window; put Arena in front with a click on its
  taskbar button (`SetForegroundWindow` / `SetWindowPos` from a shell are
  refused by the foreground lock). Then the same gate passed (11 / 14
  uneven).
- **"nothing captured" on BOTH clips while `SP-program-MAX` reads clean =
  Arena keeps its Spout mutex ABANDONED** (#318, 13.11.2026): a reader
  killed while it held `Arena - Screen 2_SpoutAccessMutex` (wall-bridge's
  engine, `Stop-Process -Force`) leaves it to an Arena thread that never
  releases it (Spout 2.007.017), and SpoutGL waits it out on every poll.
  wall-bridge ≥ 0.2.16 reads past it (`lock_bypassed` > 0 in its windows),
  so the wall stays up while the gate is blind. Freed by ONE Arena relaunch
  while wall-bridge runs (its 0 ms probes take the abandoned mutex and
  release it before the new sender opens; `lock_bypassed` 0 after), then the
  look back through Companion's scene (the reload connects no clip,
  `reference_companion_snv`). Any A/B that restarts a Spout reader stops it
  gracefully (wall-bridge ≥ 0.2.17: `POST 127.0.0.1:8930/api/stop`).
- **What it does not see.** The bridge, Surround and the LED processor: a
  clean take says nothing about the screens. A clean take covers only its
  40 s, and the judder comes in waves. `--dxcam` stays for a wall on the
  desktop (PP).
- **Arena's sender keeps no frame count**, so every Spout read answers:
  `NewPictures` calls a poll with the same bytes as the last one a poll
  with nothing new, as an empty dxcam grab.
- **Polls stay `SPOUT_POLL_GAP_S` (0.3 ms, spun) apart** (#272, 2.11.2026).
  wall-bridge reads the same sender: with no gap the polls raised its failed
  tries at `Arena - Screen 2_SpoutAccessMutex` from 3-20k to 51-66k a minute
  (A/B/A x2). Takes at 0: 4-14 uneven boundaries and one refused; at 0.3 ms:
  2-6 (n = 4). A gap of 0.9 ms or a 1 ms sleep leaves too few timed intervals
  (exit 5). That the polling caused the refusals is not proven.
- **A copy cut by a seam is left out (`same_scale`, 30.10.2026):** SNV's
  output is slices of the composition, and a copy across one read 58.33 px
  cells beside 60. Its samples sat near the cell edges, each bit change read
  as a blend, and every 128th frame read `disagree`: 10 "lost" frames per
  40 s on Spout and NDI alike. A count equal on both arms is the reader.
- **A Spout picture's instant is off by up to `SPOUT_TIME_ERROR` 3 ms**
  (`analyse(time_error)`): it lands when Arena finishes it, not on a refresh
  (intervals 26-41 ms for 33.3). At dxcam's 0.5 ms every take read 20-47
  `inconsistent` boundaries, so no take could be `clean`; 2 and 3 ms read
  both clips clean, 4 ms and more leave `unresolved`. A slip (50 + 16.7 ms)
  still reads uneven (`test_wall_spout.py`).
- **The rate check allows for its own noise** (#272, 6.11.2026, `rate_noise`):
  rounding Spout's jittered intervals to whole refreshes flips those near a half
  refresh, and over a take that moved the sum past `RATE_TOLERANCE` (a healthy
  Arena read 60.13-60.54 Hz, exit 5). The tolerance is now the larger of it and
  three standard errors of what the rounding took off; a constant offset or
  intervals on half refreshes (`HALF_REFRESH_SHARE`) get none. Under heavy
  jitter a far wrong rate can pass here and then reads as judder, never clean.
- **A picture's acquire window ends at `receive`** (`NewPictures.update_frame`,
  the shape `time_acquire` stamps): the read-back of each new picture waits
  ~4 ms on the GPU copy.
- **It reads 24 rows of the strips (`SPOUT_ROWS`), never the whole
  output** (v2: no region given; the gate passes none since 18.12.2026). The reader looks at the
  whole picture once, finds the copies and polls the middle of the rows
  their strips share and the columns ± a cell of at most 4 of them
  (`capture_region(max_rows)`; `located.region` in the report and the
  spec's log line), so a change of Arena's wall mapping needs no new rows.
  A poll on SNV: 7680×1080 16 ms, 3030×150 1.75 ms, 3030×24 0.58 ms (a
  timed interval needs ≤ 1.67 ms, else exit 5, "only 2 intervals timed").
  `SP_WALL_REGION` stays a manual override, an area to look in: it must
  then hold a whole ruler and its strip.
- **A manual measurement on the box checks the rig lease FIRST, and
  before each round** (17.10.2026: an overnight layer A/B cut SP-program
  and bypassed Arena layers for 6 min inside camera-box's 8 h av-soak,
  whose lease the deploy honoured). It does not apply to a read-only
  capture. Any script that cuts the program, switches an Arena source or
  bypasses a layer runs `diag\wall-bridge\lease_free.ps1` first. That is
  `scripts/rig_lease_gate.py` with `--max-wait-seconds 0`: exit 0 = free,
  3 = another repo holds it. The script does not start while the lease
  is held, and stops and restores when another repo takes it mid-run
  (`layer_ab.ps1`, `test0_rot.ps1`). Tell the holder's session (ListAgents
  → SendMessage) what overlapped, if anything did.
- **The first manual take (16.10.2026 19:00Z, `wall-30` through MAX on
  L4 / L5):** verdict `defects`: 521 jumps back and 1040 of 1708 boundaries
  held the wrong number of refreshes in 40 s. So the gate was red on the
  day it landed, as the owner saw the wall.

## Box procedure (main session, once per box)

1. Put camera-box's clip on the box as
   `C:\ProgramData\SongPlayer\bench\measurement-clip-v1-128s.mp4` (dev1:
   `~/.claude/work-products/issue-1404/measurement-clip-v1-128s.mp4`,
   20 784 509 B, sha256 `a0118ad7 74191253 b7dad88f 4548ba7e 89a9975f
   6466782b 089424a0 f770a748`).
2. `POST http://<box>:8920/api/v1/test-item/import` with
   `{"file":"measurement-clip-v1-128s.mp4"}` → 200 `imported` (again:
   `already`); the log line `test item: the measurement clip is the test
   item`.
3. `GET /api/v1/test-item` → `imported: true`; `/api/v1/ndi/health` has an
   `SP-test` row.
4. #272, the wall clips: copy `wall-clip-v2-{24,25,30}fps-60s.mp4` (dev1
   `~/.claude/work-products/issue-272/`, next to v1's; sizes and sha256s
   in `test_item_clips.rs`) into the same bench dir, then `POST
   /api/v1/test-item/import` with NO body → 200, each listed clip
   `imported` / `already` (`absent` for a file not copied, never an
   error); `GET /api/v1/test-item` → `clips[*].imported`. The v1 files in
   the bench dir are no listed clip any more (delete them by hand); the v1
   cache pair goes at the next start (self-heal, a superseded duplicate).
5. After the deploy that carries v2: the gate's log line names `located`
   (copies, `cell_px`, region). SNV's wall at ~2× should show 3–4 whole
   copies of ~40 px cells.

## Tests

`program_burn_tests.rs` (payload, place vs the slots and the clip, paint,
copy, rqrr round trips, the notice), `program_item_tests.rs`,
`program_output_tests_burn.rs` (FHD canvas over the mock: off = the same
allocation, on = the burn in a copy, the source untouched, standby unburned,
a fade, the published item), `handle_pipeline_event_tests_item.rs`,
`api/program_tests_burn.rs`, `test_item_tests.rs` (args, sha gate, import
with a fake transcoder), `test_item_tests_queues.rs`, `api/test_item_tests.rs`
and the read-only `e2e/post-deploy-test-item.spec.ts` (never turns the burn
on, never starts the item, never cuts).

#272: `test_item_tests.rs` also pins the clip list (camera-box's clip
unchanged, the wall clips' generated sha256s, unique ids / files / hashes),
`clip_named`, each clip's cache names, an import as the matching clip, one
playlist for every clip, `find_any`'s order and `import_listed`'s five
outcomes; `api/test_item_tests.rs` the GET's `clips`, a start by name / by
default / refused / 404, a stop with any clip, the list import (absent,
`wrong_file`, `503`, unreadable bodies), its status and pipeline rules; the
post-deploy spec reads the list. The scripts: `scripts/tests/test_wall_clip.py`
(Gray code, layout, any quarter band, frames, the pinned encode, a failed
encode leaving no ffmpeg and no partial file) and
`scripts/tests/test_wall_frames.py` (reading a picture: blends, bands, ×4 +
noise, the band median, the named failures, the pacer's rule and its dead
band tied to `pacer_blend.rs`), `test_wall_locate.py` (v2: the clip read
under 1×–3× of its width at offsets across it, a quarter of the width and
height across every phase of the copies, blur, a dimmed clip beside a
bright overlay, indices across the clip whole and 4× with no false copy, a
copy placed by its ruler only — a covered ruler, an index-0 strip, the
digits, a copy the capture cuts —, disagreeing copies and the majority a
capture keeps, and every bound of `bright_mask`, `ruler_candidates`,
`group_candidates`, `ruler_rows`, `ruled_strips`, `capture_region`,
`find_clip`, a copy reading only its own strips across a slice seam,
`read_sums`; `test_wall_capture.py`: `capture_dxcam` on a fake camera,
`read_video`'s looks; hand mutants of the v2 code (a scratch harness on
dev1, not CI): 122 of 124 killed, the two left equivalent:
`group_candidates`' look-back stop `>` for `>=` (a candidate that far can
never match) and `clip_copies`' `<=` for `<` against `SAME_PICTURE` (as
for `disagree`: positions are multiples of 1/256)), `test_wall_frames_analyse.py` (one sample
per refresh: every grid phase through the program's byte blend at 24 / 25
/ 30 fps, loops / losses / jumps / weights / unverified steps at 60 and
50 Hz / judder / the song-end clamp at every phase, a loss at the seam, a hold over 1 s there / the
300-boundary minimum / coverage / the distinct pictures: a re-show once, one
picture read two ways, the `SAME_PICTURE` edge, a run grouped by its first
reading, a frozen tail, a dead capture, across loops (from the wrap's own
step), a skipped blended boundary), `test_wall_timing.py` (the brackets: a locked recording and dxcam on time exact, 120 / 240 fps cameras proving counts and finding judder, cameras too coarse — 60 / 59.94 / 50 / 30 fps on 60 Hz, 60 fps on 50 Hz, 120 fps on 144 Hz, 60 fps on 75 Hz — never calling judder and never calling it clean, `unresolved`, a stall at the start, middle and end, blind refreshes hiding one boundary per refresh at 60 and 50 Hz, `hidden_refreshes`, `unseen_refreshes`, `held_range`, a frozen wall (dxcam only), the judged share, the required rate; round 6: unreadable pictures after the last boundary, cameras' pts on 1/90000, 1/10000, 1/1000 and 1/600 timebases, a rate within its tolerance either way, judder a box stall hid from dxcam; round 7: a grab preempted 2–40 ms before its acquire, an impossible bracket, a locked capture ending on unreadable pictures, a camera exposure mixing two boundaries) `test_wall_capture.py` (round 7: `--locked` checked, a rate that cannot be checked) and `test_wall_still.py` (#279: the still span of a clean capture, of an output presenting nothing, of a starved capture, a still head and tail, one picture, no span or blind spans)
(`av_sync_check.gray_video_args`, `showinfo_pts`, `read_video` against a
stand-in ffmpeg — pts, a half frame, a failed exit, the kill when a read
fails —, `poll_blind`, `check_present_rate`, `main`'s exit codes for a
video and for a simulated dxcam capture — a late poll, 20 and 10 ms grabs,
a 12 ms lag, a wall that stopped, a wrong or missing `--refresh-hz`, a bad
`--region`, `--locked` with dxcam), their shared fakes in
`scripts/tests/wall_fakes.py` (the clip's frames, the program's byte blend,
the pacer's readings, the wall's refreshes as a camera samples them, a
simulated dxcam capture), all numpy-only for CI's Eval Checks job, whose
ruff lists name the wall scripts (`wall_clip.py`, `wall_frames.py`,
`wall_locate.py`, `wall_analysis.py`, `wall_spans.py`). Hand mutants of `wall_frames.py` / `wall_analysis.py` (every
threshold, guard, bound and exit code; a scratch harness on dev1, not CI)
were run after each review round and the tests extended until none
survived; an equivalent one is removed from the code instead.

Two gotchas of that harness and of editing these scripts (#272 v2):
- A harness that runs the tests on a COPY of `scripts/` must also copy
  `crates/sp-server/src/playback/pacer_blend.rs` to the same place
  relative to it: `test_the_reader_s_dead_band_is_the_pacer_s` reads it
  through `parents[2]`, and without it every mutant reads as killed.
  Run its pytest with `-x` and 4 workers; count the results (a pool cut
  short by a timeout prints no line for the mutants it never ran).
- `wall_frames.py::time_acquire` holds a pre-existing `except
  AttributeError: pass`. The airuleset pre-write hook refuses a whole-file
  Write that contains it: change the file with Edit, or splice the new
  parts around the untouched functions with an anchor-asserted script.
