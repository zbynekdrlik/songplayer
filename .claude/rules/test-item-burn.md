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
  - "scripts/window_in_front.py"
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

The full text of this rule is in `.claude/rules-reference/test-item-burn.md`, which is not loaded automatically: before you change this area, grep that file for the topic, or take the line number from the index, and read that section there.

## Index of the full text (line number: section)

- 10: The burn (`playback/program_burn.rs`, pure)
  - 12: Payload = #151's: `P{run}.{frame}.{gen_ts_ns}.{crc32}`, CRC-32/ISO-HDLC of the dotted body (#151's fixture…
  - 16: **Its place is NOT #151's.** #151's bottom-right `(1578, 738, 302, 302)` IS camera-box's `BurnSlot::BottomRight` (`src/burn_regions.rs`…
  - 27: The paint: luma 16 / 235, chroma 128, nothing outside the square, into a COPY: the source's own picture is what `SP-program-MAX` and the…
  - 31: #388: NDI `SP-program` is UYVA, the GPU readback (#279): the UYVY plane (`U Y0 V Y1` per pixel pair, rows of `width · 2` bytes), then the…
  - 43: `program_burn_tests_uyvy.rs`: `paint_uyvy`'s bytes pixel by pixel, the UYVA square opaque and nothing else, an rqrr round trip of…
- 51: The item on air (`playback/program_item.rs`)
- 73: The test item (`test_item.rs`, `api/test_item.rs`)
- 99: The clip list and the wall clips (#272 lane 1)
  - 105: `test_item_clips.rs`: a pinned LIST
  - 113: **Clip v2 keeps the rows** (20.10.2026): its song / title say v2, so its cache names are new and the import records each row anew…
  - 118: `import(file, clips)` imports a file as the listed clip whose sha256 it has, under that clip's names; `import_listed` takes each clip from…
  - 122: Routes: `POST /start` with no body / `{}` = camera-box's clip, `{"clip": "<name>"}` = that clip, `400` with a fixed text for an unknown…
  - 134: Loop's memory keeps the clip started LAST
  - 140: `scripts/wall_clip.py` (the generator, deterministic)
    - 142: Clip v2 (20.10.2026): read under ANY zoom of the width.
    - 147: Cells of `W / 192` px (20 at 4K; a width that is a multiple of 960 is the 4K layout scaled).
    - 153: Any window of 40 cells holds a whole copy, so ANY quarter of the width (48 cells) holds one at every offset, 8 cells (161 px at 4K) to…
    - 156: A static RULER over each copy's strip
    - 163: Per band, of its height: digits 6–30 %, ruler 40–48 %, strip 52–76 %; any quarter of the height holds a whole band.
    - 168: The digits (`0037 25 FPS`, a 5×7 numpy font, 4 px font pixels at 4K) sit in each copy's bit cells, luma **80**: 40 over the background…
    - 173: Raw yuv420p (luma 16 / 235 / background 40, chroma 128) into libx264 on ONE thread, `veryfast` crf 16, GOP = fps, no B-frames, BT.709 tv…
  - 182: `scripts/wall_frames.py` (the reader) + `wall_locate.py` + `wall_analysis.py`
    - 194: Finding the copies (`locate`, v2), wherever they sit, at any scale:
    - 210: **Reading (`read_sums`):** each copy's cells' sums per row (`cell_sums`: its 8 sampled columns per cell, `CELL_SAMPLES`, over the central…
    - 221: A capture locates ONCE, then keeps only each picture's cell sums
    - 239: One picture = within `SAME_PICTURE`
    - 243: `analyse`, per step vs `fps / 30`: slack = 8 Q8 + the larger of the pacer's dead band (2 ms × fps: a boundary inside it shows the plain…
    - 256: `capture.still_ms_max` / `held_ms_max` (#279 P3a's A/B, `scripts/wall_spans.py`, imported by `wall_analysis.capture_report`): the longest…
    - 270: `distinct_boundaries` (#279 P3a's A/B, `video-decode.md`): the distinct pictures the boundaries showed, numbered on across the clip's…
    - 291: What a clean verdict means (the owner's ruling, #272 comment 6170760353):
    - 298: The capture's timing is read as BRACKETS (review round 5, which replaced rounds 2–4's blind-span rules; round 6 gave them an error term):
    - 336: What the capture did not see excuses at most one boundary per refresh a boundary takes, no more.
    - 351: **The gate's rate:** it checks its `--refresh-hz` against the primary display's refresh SongPlayer measures (`refreshRateFailures`…
    - 354: **Judder**: every boundary must be on screen for the refreshes the WALL's rate gives on the grid (`refreshes`: 60 Hz on 30 = 2; a rate the…
    - 393: The clip LOOPS (`step_count`, `seam_steps`): the song's last boundary shows the clip's last frame PLAIN wherever it lies in it (no next…
    - 414: **Verdict**: `defects` (any loss, jump back, cadence error, weight mismatch, judder, a frozen wall, or no boundary) → exit 1; else…
    - 435: Capture glue: `--video FILE --refresh-hz R [--locked] [--width W]` (`read_video`: `av_sync_check.gray_video_args` — the A/V gate's own…
    - 455: Measured on dev1 (#272 comment 6164962209): every frame of the three clips reads back (also through `read_video`'s pts path: 1440 / 1500 /…
    - 464: The clip's song / artist go to the wall's title clip like any song's (nothing treats the test playlist apart there): a strip the title…
- 470: The post-deploy wall frame gate (#272 lane 2, `e2e/post-deploy-wall-frames.spec.ts`)
  - 479: **What it does (SNV only).** `post-deploy-pp.config.ts` lists its specs by name and does not take this one. - It reads `GET…
  - 506: **The verdict:** the sender's is `e2e/wall-frames-gate.ts::wallFramesFailures`; Arena's output is `e2e/wall-bridge-gate.ts::engineFailures`…
  - 518: Why no reader of Arena's output (#272, 18.12.2026, A/B/A/B/A on wall-30, wall-bridge's counts):
  - 526: "decoded 0" names what covers the clip
  - 571: It is RED while the wall judders.
  - 573: Arena's output is wall-bridge's to read (owner, #272, 30.10.2026: the reference is Arena's output, before wall-bridge).
  - 579: A reboot with the wall TVs off leaves it unable to measure (6.11.2026).
  - 586: Exit 5 at 58–59 Hz with Arena's window COVERED
  - 595: "nothing captured" on BOTH clips while `SP-program-MAX` reads clean = Arena keeps its Spout mutex ABANDONED
  - 607: **What it does not see.** The bridge, Surround and the LED processor: a clean take says nothing about the screens.
  - 611: Arena's sender keeps no frame count
  - 614: Polls stay `SPOUT_POLL_GAP_S` (0.3 ms, spun) apart
  - 620: A copy cut by a seam is left out (`same_scale`, 30.10.2026):
  - 625: A Spout picture's instant is off by up to `SPOUT_TIME_ERROR` 3 ms
  - 631: The rate check allows for its own noise
  - 638: A picture's acquire window ends at `receive`
  - 641: It reads 24 rows of the strips (`SPOUT_ROWS`), never the whole output
  - 651: A manual measurement on the box checks the rig lease FIRST, and before each round
  - 662: The first manual take (16.10.2026 19:00Z, `wall-30` through MAX on L4 / L5):
- 667: Box procedure (main session, once per box)
- 692: Tests
  - 704: #272: `test_item_tests.rs` also pins the clip list (camera-box's clip unchanged, the wall clips' generated sha256s, unique ids / files /…
  - 753: Two gotchas of that harness and of editing these scripts (#272 v2):
  - 754: A harness that runs the tests on a COPY of `scripts/` must also copy `crates/sp-server/src/playback/pacer_blend.rs` to the same place…
  - 760: `wall_frames.py::time_acquire` holds a pre-existing `except AttributeError: pass`.

<!-- rules-split 4e7dab65 a68549f6 dff4a3c0 9ce6bc9e 5e2be945 d4ef9184 2b6979d9 24366cb1 02fb08ee e0c1749c 611bae56 ba1d6021 c380a82f 32d8e9e5 98c55019 afd91ed5 05608eb3 8b115032 8b1a2bca 0faf8d3c 72108534 5727e0a0 53ef3a0d 3960f98f -->

## Newest sections, in full

## The post-deploy wall frame gate (#272 lane 2, `e2e/post-deploy-wall-frames.spec.ts`)

[… the earlier parts of this section are in the reference file]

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
  timed interval needs ≤ 4.17 ms, else exit 5, "only 2 intervals timed").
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
`program_output_tests_burn.rs` (over the mock: off = the same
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
`wall_locate.py`, `wall_analysis.py`, `wall_spans.py`, and `window_in_front.py`, whose
line a failed gate adds: with another window in front Arena loses ~10× more refreshes, #272). Hand mutants of `wall_frames.py` / `wall_analysis.py` (every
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

## PP's wall gate (#272, 29.12.2026)

- `e2e/post-deploy-pp-wall.spec.ts` = SNV's take 2 alone (`e2e/wall-take.ts`, shared): PP has no wall-bridge for a verdict on Arena's output, and no SongPlayer clip runs there until the operator presses a scene. Its reader leaves 12-92 of 1201 boundaries open: the read-back waits 7-22 ms on PP's GPU, at any process priority, and a GPU timestamp on the copy closes none (29.12.2026, 14 takes). So `ownClock`: `max.send_late` + `coalesced` over the take count instead of them. Beside one more reader on the GPU 66-79 stay open, beside two 294-356, and Spout's frame count (one read-back per picture) closes none, so there is no limit on them but the reader's 300 judged; `send_at_us` p99 a refresh over p50 fails the take too. wall-25 and wall-30 must be imported at PP too (the import steps above).
- `scripts/prepare-measure-venv.ps1` prepares the reader's Python for both workflows.
