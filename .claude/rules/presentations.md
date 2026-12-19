---
paths:
  - "crates/sp-server/src/presentation/**"
  - "crates/sp-server/src/api/presentations*.rs"
  - "crates/sp-server/src/api/scrub*.rs"
  - "crates/sp-server/src/db/migration_v47.rs"
  - "crates/sp-server/src/db/mod_tests_v47.rs"
  - "crates/sp-server/src/db/migration_v48.rs"
  - "crates/sp-server/src/db/migration_v49.rs"
  - "crates/sp-server/src/db/mod_tests_v49.rs"
  - "crates/sp-server/src/db/migration_v51.rs"
  - "crates/sp-server/src/db/mod_tests_v51.rs"
  - "crates/sp-server/src/db/migration_v52.rs"
  - "crates/sp-server/src/db/mod_tests_v52.rs"
  - "e2e/presentation-trim.spec.ts"
  - "crates/sp-server/src/playback/pacer_crossfade*.rs"
  - "crates/sp-server/src/playback/paced_producer_tests_from_black.rs"
  - "crates/sp-server/src/playback/tests_slideshow.rs"
  - "e2e/presentation-slideshow.spec.ts"
  - "crates/sp-core/src/presentation*.rs"
  - "crates/sp-decoder/src/split_sync_part.rs"
  - "crates/sp-decoder/src/split_sync_tests_part.rs"
  - "crates/sp-decoder/src/split_sync_tests_still.rs"
  - "crates/sp-decoder/src/nv12_fade*.rs"
  - "crates/sp-server/src/playback/*tests_trim.rs"
  - "sp-ui/src/components/presentation_*.rs"
  - "sp-ui/src/components/uploads.rs"
  - "crates/sp-core/src/upload_queue*.rs"
  - "e2e/presentations-upload-app.spec.ts"
  - "sp-ui/src/pages/presentations.rs"
  - "e2e/presentations.spec.ts"
  - "e2e/presentation-trim.spec.ts"
  - "e2e/post-deploy-presentation.spec.ts"
  - "e2e/mock-api.mjs"
---

# Presentations (#362)

The owner (7.12.2026): someone with prepared files (pictures, videos, MP3s, a
YouTube link) prepares them in SongPlayer's web and plays them by a click,
with pause and seek. Design: #362 comment.

- **A presentation = a playlist of kind `presentation`** (`presentation::store`):
  mode `single`, active (so it has a pipeline and a scene, `SP-pres<id>`), no
  YouTube URL. Its items = its `videos` rows + V47 `presentation_items`
  (order `position` 0.. with no gap, `item_kind` image|video|audio|youtube,
  `title`, `source_name`), gone with the playlist or the video.
- **Queues:** `db::queue_row!` carries `presentation::not_presentation_item!`,
  so no song worker (lyrics, stems, dub, upgrade, metadata) takes an item;
  the download queue (`DOWNLOAD_DUE`) does NOT use `queue_row!` any more —
  it keeps only the test item and removed rows out, so a YouTube item is
  downloaded. A new queue that should skip items uses `queue_row!`.
- **What a file is** comes from ffmpeg's own `-i` description
  (`probe::classify`, no ffprobe on the box): a still-image codec with no
  audio and ONE picture long (no duration or ≤ 200 ms: an animated GIF or an
  MJPEG clip is a video) = image, any other video stream = video, an
  `(attached pic)` is no video (an MP3's cover), audio alone = audio,
  nothing readable = refused; an iPhone HEIC (`hevc` in its `Still
  Picture` profile, one picture) = image — never `hevc` + no duration alone
  (a raw `.hevc` video reads `Duration: N/A` too);
  `rotated` = a `displaymatrix` / `rotation of` line. A phone JPEG's EXIF
  orientation is NOT seen by ffmpeg 6.1 (review round 2): the box's
  ffmpeg is checked live (#362 checklist).
- **Conversion** (`convert`): H.264 with no rotation copied (a copy keeps a
  phone's rotation tag, which Media Foundation ignores), other video one
  libx264 (ffmpeg turns it upright); every sound one-pass
  `loudnorm=I=-14` into 48 kHz stereo FLAC, silence when none; an MP3 gets
  a black 1080p picture of its length; an image = **ONE picture**
  (#378: `-vf <scale> -frames:v 1 -r 1`, a 1 s clip, `PICTURE_MS`) and
  1 s of silence. #388: the image is scaled to FIT 1920×1080 with NO pad
  (`convert::SCALE_FIT` = `scale=1920:1080:force_original_aspect_ratio=decrease:force_divisible_by=2,setsar=1,format=yuv420p`;
  checked with ffmpeg: 3001×4003 → 810×1080, 301×99 → 1920×632): the
  file is the photo alone, its bars each output's fit, transparent on
  Spout and NDI (`gpu-max.md`, `program-bus.md` "Transparent bars on
  NDI"). Photos imported before keep their black-padded 1920×1080 files
  and play as they did (whole, opaque bars: picture pixels). Measured on dev1 (load 3) for a 4032×3024 JPEG: 0.29 s /
  0.3 CPU-s, where the 2 h still (7200 pictures, `tpad` + `fps=1`) took
  19.3 s / 103 CPU-s here and 45-55 s on SNV. The import reads the made
  video back through ffmpeg and fails when it has no video stream. The
  ENGINE holds the picture (see "A photo stands" below); images made before
  #378 keep their 2 h files (1 picture a second) and play through the same
  path. ON program the audio fault ledger with a photo is read live on SNV
  after the deploy (#378's box line), never assumed.
- **ffmpeg is a heavy child** (`import::ContainedFfmpeg`): ONE import at a
  time (`ONE_IMPORT`), NEVER in the heavy slot — an operator waits for it,
  and a CPU-idle stem separation / lyrics isolation of a 2 h video holds
  the slot for an hour (measured 8.12.2026, the post-deploy upload timed
  out twice); the memory floor checked on its own
  (`heavy_slot::wait_for_memory_floor` against `IMPORT_MIN_FREE_BYTES` = 1 GiB
  of free RAM and commit — never the 4 GiB ML floor: SNV's free commit
  sits at ~1.8 GiB while a lyrics isolation runs; 15 s re-checks; the import reads
  `waiting` meanwhile, the page "čaká, kým dobehne iné spracovanie"), the containment refreshed first
  (`refresh_containment`), BELOW_NORMAL + CREATE_NO_WINDOW, `-threads 3`
  (`IMPORT_THREADS`), in the heavy Job Object (`assign_child_job`: CPU
  cap, affinity, low memory priority), `kill_on_drop`. Ten phone videos
  never run ten encodes next to live playback.
- **Upload in 8 MiB parts** (`upload::Uploads`; Cloudflare caps a body at
  100 MB): start → each part at its index (exact length, any order, a resend
  rewrites, written in place into `<data dir>/uploads/<uid>.part`) → done
  (every part, optional sha256 — the browser sends none); an upload belongs
  to the presentation it was started for (another one's part / done = 404);
  idle 1 h = swept; the first use after a start deletes every `.part` and
  `pres-*.importing-*` an earlier process left.
  The part route has its own `DefaultBodyLimit` (8 MiB + 1 KiB).
- **A file sent whole waits for its import ON DISK (#384)**: a box E2E
  restarted SongPlayer while the owner's photos 21-33 waited, and they were
  gone (the waiting imports lived in memory, the start deleted their
  files). `done` now renames `<uid>.part` to `<uid>.ready` + writes
  `<uid>.ready.json` (`presentation::pending::keep`: presentation, name,
  size, `order_ms`); `run_import` forgets the record once the import ended
  (it deletes the file itself); `api::presentations::spawn_resume` (called
  in `lib.rs` with the AppState) waits for the tools, lists every
  `pending::left` as `waiting` and imports them one after another in their
  order, dropping one whose presentation is gone. A start still deletes
  `.part` (a file not sent whole: the browser's queue sends it again).
  `imports` is listed by `order_ms`, then the upload's number, never the
  id's text (`u…-10` sorted before `u…-4`, #372 follow-up).
- **The files go one after another (#372)**: ONE queue, each file's
  upload starts after the one before answered `done`, so the items land in
  the order the files were picked or shared (in parallel they landed in the
  order they FINISHED; a later pick goes to the back of the queue). The
  server keeps that order because each import's task takes the fair
  `ONE_IMPORT` lock long before the next file's parts are up. Mock knob
  `/__mock/presentations-part-delay {name, ms}` (cleared by the reset)
  holds one file's parts.
- **The queue is the APP's, not the page's (#377)**: the owner left the
  page mid-upload, the page-owned tiles and waiting files went with it, and
  he sent a 1.5 GB file twice. `components/uploads.rs` `Uploads::install()`
  runs once in `App` (a context, like `Program`): the queue
  (`sp_core::upload_queue`: order, state, texts, unit-tested), the files by
  key, ONE runner, a `landed` counter the page watches to read its items
  again at once. `/prezentacie` renders its presentation's tiles from it (a
  `<For>` keyed on key + state, text and bar reactive, so a progress tick
  rebuilds no tile) and hands files to `uploads.send`. A failed file stays
  until its ✕ (`presentation-sending-dismiss`); deleting a presentation
  forgets its files (`Uploads::forget`). The top bar's `upload-indicator`
  (`UploadQueue::summary`, "Nahrávam „x" 45 % · čaká 2") shows on every
  page while there is something to say, made once per appearance (text
  reactive); a click selects `UploadQueue::focus` (a failure first, else
  the file being sent) and opens the page. `beforeunload` asks only while
  `busy()` (Chromium shows it only after a user gesture: a spec clicks
  first). Spec `e2e/presentations-upload-app.spec.ts`.
- **Import** (`import`): id `up` + 9 hex of the file's sha256 (11 chars, the
  cache layout's id shape; the same file twice = one video row, two items),
  temps `pres-<id>.importing-{video,audio}` in the cache, renamed when both
  are made, removed on every path, the upload deleted. It runs AFTER the 202
  (`api/presentations.rs::run_import`); its state (`importing` / `failed` +
  reason) is listed on `GET /api/v1/presentations/{id}` `imports`, a
  failure for `FAILED_KEPT` (10 min). A pair already in the cache (the same
  file in another presentation, same title) is taken, never made over a
  file that may be playing. Removing an item deletes its video row only
  when no other item points at it.
- **Playing** (ROZHODNUTÉ, owner 7.12.2026: "1"): a tap plays the item OFF
  program through the existing `POST /api/v1/playlists/{id}/play-video`;
  "Na program" cuts the program to the presentation (`POST
  /api/v1/program/cut`, the shared `CutButton`, #379: red only while the
  program's source is this presentation); an item already playing off program goes on, now on the wall,
  and from then a tap plays on the wall. NOTHING starts an item by itself
  (except the opt-in slideshow's natural end, #378 below):
  `VideoSelector::select_next` returns `None` for kind `presentation` (a
  cut, an item's end, ⏭, a failed item). Review round 3 measured why not
  "the current item": a failed item retried forever, a paused item
  restarted from 0:00 on a cut back, Continuous / ⏭ repeated it. A paused
  item resumes from its own point with ▶ (`handle_engine_play`'s snapshot); a seek while paused moves that point to
  the pipeline's `Seeked` report (`seek.rs::seeked`; live SNV 8.12.2026: ▶
  replayed the pause point). Pause / seek are the shared Player's. "Zmazať
  prezentáciu" asks once more in the page, then `DELETE
  /api/v1/playlists/{id}`.
- **Thumbnails** (`thumb.rs`, the page redesign): `GET
  /api/v1/presentations/{id}/items/{item}/thumb` = one JPEG of the made
  video (`thumbnail=25,scale=320:-2`), made at the first ask through
  `ContainedFfmpeg`, ONE at a time, under `<data dir>/thumbs/v<video id>.jpg`
  (temp `.making.jpg` renamed; nothing written = an error, never an empty
  file); 404 for a sound / an item not made yet, 503 before the tools. The
  file goes with its last item (`forget` in the remove route) and, for a
  presentation deleted whole, at the first thumbnail asked after a start
  (`sweep_thumbs_once`). The SNV gate fetches the picture's thumbnail live.
- **The seek bar's pictures** (#380, `scrub.rs`, routes `api/scrub.rs`), of ANY
  video row, songs too: `GET /api/v1/videos/{id}/scrub/{strip}` = ten 192x108
  key pictures of one tenth of the file, `…/scrub/at/{ms}` = the picture that
  stands there (the last one not after it), 640 px, not kept.
  - A strip is made at its first ask and kept as `<cache>/{youtube
    id}_scrub_{n}.jpg`; the daily cache sweep takes it with the video. ffmpeg
    opens the file ten times (`-ss` before each `-i`, `-skip_frame nokey`), so
    it costs the same for a 2 h file as for a song. Measured on dev1 (load 25):
    0.8 s wall, 0.8 s CPU, 315 MB for 1.5 GB / 2 h of 1080p, 1.1 s for a 4K AV1
    song; 15 to 21 KB a strip. One pass over the 2 h file takes 14 to 21 s, a
    hundred seeks in one process 2.7 GB.
  - One ffmpeg at a time with the thumbnails (`thumb::MAKING`), contained, 30 s
    at most, the import's 1 GiB floor checked before each: under it, for a
    sound or a still, or with nothing written: 204, the bar shows the time.
  - `cache::SONG_FILES` is held from reading the row to ffmpeg's end (Windows
    refuses to rename an open file). So NO play path may ever take that lock:
    `tests_trim.rs::no_play_path_waits_for_the_song_files`.
  - Known limit: a file with few key pictures (slides, one a minute) shows an
    earlier one in its strips; the exact picture is right.
- **UI layout (owner 8.12.2026, mockup `docs/mockups/presentations-v1.html`,
  approved; the whole web follows #248's v2):** presentations on the left,
  tiles on the right (thumbnail, kind + length badges, purple frame = plays
  off program, red = on program — read from the WS now-playing in a Memo),
  rename by tapping the title (Enter saves; the field's later blur must not
  save again — only the edit still open is saved), drag a tile onto
  another, or ⋯ (← Skôr / Neskôr → / Odstrániť); "Zmazať" in the page's ⋯;
  the shared Player with `presentation=` (no ⏮ ⏭ mode mixer lyrics, no seek
  row for a still) and the page's own ⏮ / ⏭ = the tile before / after.
- **UI** `/prezentacie` (tab "Prezentácie", class event-prep): the shared
  `PlaylistPicker(kinds=["presentation"])`, a tap plays, ↑/↓/✕, files
  (`accept="image/*,video/*,audio/*"`, a phone's camera roll), a YouTube
  link, "Na program", delete, the shared Player; read again every 2 s, the
  view set only when it changed (a tap is never lost to a rebuild), every
  read in a task that may outlive the page a `try_*`.
- **Mock:** `/api/v1/presentations*` in `e2e/mock-api.mjs` (kind from the
  file name's extension; the item appears at `done`), `/__mock/presentations`
  + `/__mock/presentations-reset` (also removes their playlists from the
  shared fixture). Spec `e2e/presentations.spec.ts`.

## An item's start, end and fade (#376)

Design: the two design comments on #376. The file is never cut. V48 gives
`presentation_items` `start_ms` / `end_ms` (NULL = the file's own) and
`fade_ms` (NOT NULL, default 1000, 0 = none): they belong to the ITEM, so one
file twice plays two parts. A picture has none of them.

- **The path:** `sp_core::presentation_trim` (`Trim` = the points, `Part` =
  points + fade; validation, the end rule, the gain, the page's texts) →
  play-video's `item_id` → `store::part_of` → `EngineCommand::PlayVideo.part`
  → `PlaylistPipeline.part` (every other Play clears it, `begin_play`) →
  `PipelineCommand::Play.part` → `paced_producer::start_song` →
  `SplitSyncedDecoder::set_part` (`split_sync_part.rs`). A song's part is the
  default: its decoder never gets one, so nothing of this runs for it.
- **Start:** the open begins at the point (the Play's start position), never
  play-then-seek. With a point set, a refused start seek FAILS the Play
  (one `Error`, its answer) instead of playing from 0:00, and the
  fast-forward has neither the 600-frame give-up (which hands out a picture
  from before the target) nor the 15 s stall bound while it finds pictures.
- **A tap, pause or stop acts during that search** (the second review): an
  item's fast-forward gives way after each 5 ms look (`search_slice_end`), so
  the producer sees a stop or a seek, and a command that waits ends an OPENED
  item's pre-roll (`paced_producer::preroll_is_over`, asked once a slot). The
  item still gets its one answer (`Started`), then the emit loop serves the
  command, so `PlayAnswers` holds. A song's search and pre-roll are as before.
- **A picture stands until the next one.** A recording of slides may have one
  picture a minute (an upload keeps its frame times). So the first picture
  after a start or a seek of an item is the last one at or before the target,
  stamped AT the target, and one that stays over 500 ms (`STANDS_AFTER_MS`)
  goes out again in steps of a frame period, each with its sound
  (`Synced::Stands`; a gap's sound handed out at once overflows the pacer's
  2 s). Once the end point was reached the held tail runs to it, also past
  #257's 15 s; an item's tail runs to where it ends even when its sound is out
  (`item_end_ms`: the sound is read 250 ms ahead, the picture still fades).
  Known limit: a LAST picture that stands over 10 s to the file's own end,
  with no picture after it, still reads as an early end (#277).
- **The next picture lands on the grid (#381).** The standing picture at a
  start between two pictures put every later one off the grid: it waited up to
  a slot and the sound led by up to 32 ms. Its time (`pts_ns`) is now as much
  before the start as the next picture lacks to a boundary
  (`paced_producer::to_the_grid_ns`), so the sound starts up to one slot later,
  behind silence, with the same samples and rise. The positions and the fades
  stay the file's; the steps of a picture that stands there count to the next
  one (`start_between`), so the fade stays with the sound. A start on a picture and at 0:00 shift nothing.
- **End:** the decoder takes the first picture at or past the armed end
  point for the video's end and cuts the sound at its sample, so everything
  after it is the natural end. `video_duration_ms()` is the end point then:
  #277 sees no early end (one that really stops over 10 s before it still
  is), and an item that got a picture past its end point is never one
  (`reached_end_point`: a slide that stood for 15 s before it). The title hides 3.5 s before it.
- **A seek never skips a boundary (#392, SNV walk 15.12.2026: ONE black
  picture on MAX after a paused seek).** The paced emit loop's paused
  branch sleeps to the next boundary and reads its commands BEFORE it
  services it; `Pacer::anchor_seek` anchored strictly after now and
  skipped that boundary, a hole the program bus filled with its own
  standby black. It anchors by the scheduler's latch now
  (`latched_boundary_100ns`: the pending boundary stands), songs and items
  alike. Tests: `pacer_tests_preroll.rs`
  `a_paused_seek_read_on_the_due_boundary_keeps_it_with_the_held_picture`,
  `paced_output_tests_bus.rs`
  `a_seek_while_paused_leaves_the_program_no_black_boundary` (production
  lead, taking the bus's queue per boundary: it coalesces past 10).
- **Seek, pause, resume (the rule):** a seek goes anywhere in the whole file
  (the bar is the file's). Played from before the end point, the item ends
  there; from it or past it, it goes on to the file's end; a seek back arms
  it again (`Trim::end_from`). ▶ after a pause goes on from the pause (or
  the paused seek) with the same part, never from the start point. Only a
  tap starts there. Points are read at the tap: a change never moves what
  already plays.
- **Fade:** `Part::gain(position, played from, file end)`, the same function
  for each picture's time and each sample's, so they cannot drift. It depends
  on the position, never on an event: no new fade-in at a resume or a seek.
  It ends at the end point, else at the later of sound and picture. A range
  shorter than both fades gives each half. Played from before the start
  point there is no fade-in (it would dip). The picture is scaled
  (`nv12_fade`, towards Y 16 / UV 128) on the producer thread,
  so the canvas, the blend, MAX, the preview and a program transition take
  an ordinary picture. #388 review item 2 (ROZHODNUTÉ on #388): the
  darkened copy carries its gain (`SharedFrame::faded`, the weight
  `sp_decoder::fade_weight` gave it), so every output fades the WHOLE
  canvas to black with it, bars included (Spout: `Nv12Picture::gain_q8`
  into `Composition::clear_alpha`; NDI: `Cover::faded`): a pillarboxed
  photo fading out never leaves an opaque black box over transparent
  bars; at the fade's end the frame is the standby black. A fade in from
  black (#392) carries it the same way. Pinned:
  `paced_producer_tests_from_black.rs::a_darkened_picture_carries_the_gain_it_was_darkened_at`,
  `program_output_tests_fhd.rs::a_faded_4_by_3_picture_fades_its_bars_in_black_on_ndi`.
  The producer holds the WHOLE picture and fades a copy per step, so one that stands goes through a fade either way. Measured on dev1 (Ryzen 7 5800X): 0.18 ms for a
  1080p picture, 0.78 ms for 4K, only inside the fades.
- **`video_decode` = gpu:** an item with a fade opens in the base mode
  (`video_hw_decode`): a ring frame has no bytes to scale. Fade 0 stays
  GPU-resident.
- **A cut sound** (a seek, a resume, an end point) fades over 10 ms at least
  (`EDGE_FADE_MS`), also with fade 0: a step in the middle of a tone clicks.
  At an end point the decoder does it; where a sound STARTS the pacer does
  (`Pacer::set_cut_edge` through `paced_producer::play_from`, the one call for a start and a seek): only its alignment knows the first
  sample that goes out, it drops the sound before the first picture.
- **No item named** (a page opened before #376, ⏮ on the Dashboard's
  Player): the first item of that video. Loop's replay keeps the part.
- **The bar while paused** (#380): the pipeline reports the picture a pause
  holds (`PipelineEvent::PausedOn`) and a paused seek's landing is told too
  (`seek.rs::tell_position`), so "Začiatok tu" is the picture seen. The
  resume point stays the pause's snapshot.
- **API:** `PUT …/items/{item}/trim {start_ms, end_ms}` (both replaced),
  `PUT …/items/{item}/fade {fade_ms}` (≤ 10 000); 400 for a picture.
- **Page** (`components/presentation_trim.rs`): the "Strih" row inside the
  Player, under its transport (the Player's children), for the tile picked by
  its ⋯, else the one in the Player, else the one played last. Of one file's
  two tiles the one tapped in another tab is not known: no row until one is
  picked (`presentation_view::sure_item`). "… tu" takes the position the
  Player SHOWS (`Player(shown_ms=)`) and is off unless the Player holds the
  item's file. A trimmed tile's length badge reads `✂` + the length that
  plays.
- **A save never rebuilds what is under the finger:** the row is keyed on
  the item (its values are signals) and the tile's `<For>` key leaves the
  points out (`Item::tile`). An item's saves go out in order, one at a time
  (`ItemQueues`, one queue per item), each aborted after 3 s; a tap waits for
  its OWN item's saves, 3 s at most, never for another tile's or for another
  tap, and one overtaken by a newer tap plays no more (its request is
  aborted). A read of the presentation that
  overlaps a save is dropped (`saves`): it may carry the old points. A failed
  save puts the stored value back and says so in the row. Every field of the
  row reads a `Memo` of its own text, never `asked` directly: each read of
  the presentation re-sets `asked`, and the fade field's plain closure wrote
  the stored "2,5" over a "11" still being typed, so its Enter changed
  nothing and the refusal never showed (CI 11.12.2026; the spec makes
  another tab's change land mid-typing).
- **Tests:** `split_sync_tests_part.rs`, `pacer_tests_trim.rs` (through the
  pacer: what each boundary puts out), `paced_producer_tests_trim.rs`,
  `tests_trim.rs` (the engine), `presentations_tests_trim.rs` (the router),
  `e2e/presentation-trim.spec.ts` (the mock keeps the points per item),
  and step 4 of `post-deploy-presentation.spec.ts` (live, off program).

## A photo stands (#378)

- **The part:** `store::part_of` gives a picture `Part { trim: end =
  its hold, fade 0, still: true }`: the hold is `convert::STILL_MS` (2 h,
  "until the next tap") with the slideshow off. `Part::still` is the ONE
  difference in the decoder: `item_end_ms` lets the held picture run to the
  armed end point wherever the file ends (any other item's end point never
  carries it past its file's end, `an_items_held_picture_goes_on_to_where_it_ends`).
  A still with no armed end point (resumed from past it) ends with its
  file: never a hold for ever.
- From the one picture at 0 the held steps go out at the 30 fps fallback
  (1 fps is under the steps' 10 fps floor), the second of silence with the
  first 30 of them, nothing after; the pacer reads the source ended and
  counts no underrun. #277 sees no early end (the clip's own duration is
  1 s, its one picture at 0). A pause then ▶ seeks into the held tail: the
  #257 `frame_before_end` picture holds on from there to the end point.
- An old 2 h file plays the same part: its own pictures to the end point.
- **#392 gap 3: Fit / Fill / Stretch per item.** V53
  `presentation_items.fit` (`fit` default | `fill` | `stretch`;
  `sp_core::presentation_trim::{ITEM_PLACES, place_name, place_of_name}`,
  an unknown stored text reads `fit`), `PUT …/items/{item}/fit {fit}` (strict
  body, 400 with the Slovak `PLACE_REFUSAL` for any other text, 404, 204;
  any kind), the listing carries `fit`, `store::part_of` puts it on
  `Part::place` for a photo AND a video (a song's part is the default
  `Place::Target`: each target's own rule). The decoder hands it on
  (`SplitSyncedDecoder::place`), the producer marks every picture with it
  (`to_paced_frame_as(.., place)` → `SharedFrame::placed` /
  `GpuFrame::into_placed`, a faded copy keeps it), and every output places
  it the same: MAX and the FHD Spout target (`gpu-max.md`), the CPU canvas
  (`FitPlan::placed`, `program-bus.md`), so NDI's GPU readback too. `fill`
  covers the target with the overflow cut off evenly (no bar, alpha 255),
  `stretch` covers it whole with the aspect not kept, `fit` = the whole
  picture with transparent bars (#388). A presentation VIDEO was MAX-filled
  before (the song rule); at the default it now keeps its whole picture
  (pick `fill` for the old wall look). Page: the item row's
  "Prispôsobenie" select (`presentation-trim-fit`, "Celý obrázok" /
  "Vyplniť (orezať)" / "Roztiahnuť", every option `selected`), on a photo's
  row and a video's, none for a sound; a PUT only when the choice differs
  from the one in force; it applies from the item's NEXT start (a tap, the
  advance, Previous): a picture on the wall, a paused or a looping item
  keeps its mode until then, as a trim (the row's note
  `PLACE_NEXT_PLAY_SK` after a save). The canvas and the compositor crop
  by ONE geometry: `program_transition_tests_place.rs`
  `the_canvas_crops_a_filled_picture_where_the_compositor_does` (the
  canvas's taps vs the layer's `uv_rect`, 2/256 px). Tests: sp-core `fit_tests_place.rs`,
  `api/presentations_tests_fit.rs`, `db/mod_tests_v53.rs`, the producer's
  `an_item_s_pictures_carry_its_mode_photo_or_video` /
  `an_item_s_ring_frames_carry_its_mode`, the decoder's
  `the_decoder_names_the_item_s_placement`, mock spec
  `presentation-trim.spec.ts` "an item's placement is chosen …".
  **Box read (19.12.2026, #392):** a 1080×1920 gradient photo (R = image
  row, G = image column) uploaded to „test zbynek“, each mode set, the item
  played again (`play-video`: the mode applies at the next start), cut on
  program, one picture of each target read on resolume-snv —
  `C:\ProgramData\SongPlayer\diag\fit392.py SP-program SP-program-MAX`
  (Spout, through `scripts/wall_spout.py`, the e2e venv's Python) and
  `diag\ndi392.py "RESOLUME-SNV (SP-program)" <address>` (an NDI 6
  receiver by ctypes, connected STRAIGHT to the address `GET
  /api/v1/program` `ndi.discoverable.address` names: no finder, nothing
  announced, BGRA). Expected: fit = FHD/NDI columns 656–1263 opaque (MAX
  1312–2527), fill = α 255 with R over the image's middle rows only,
  stretch = α 255 with R and G over the whole canvas. Then the program
  back, the item paused and deleted.
- **#388: a photo is placed WHOLE on every target** (#392 gap 3: the
  default mode `fit`, `Place::Fit`, for every item). MAX fills its width
  with any non-16:9 picture (#267, `gpu-max.md`), which would crop a
  portrait photo now that its file is not padded to 16:9. So the producer
  marks the item's pictures with its mode (`Part::place`,
  `SplitSyncedDecoder::place`, `paced_producer::to_paced_frame_as` →
  `SharedFrame::placed`; a faded copy, `Held::at_gain`, keeps it),
  `MaxPicture::side` passes it on as `Nv12Picture::place`, and the
  compositor places a `Fit` picture by `aspect_fit` on every target: the
  photo keeps its old geometry on the wall (a portrait photo pillarboxed,
  never cropped), its bars now transparent. A song keeps MAX's fill. An
  item decoded on the GPU (`video_decode` = gpu, off by default, never on
  PP) is a ring frame placed the same (`GpuFrame::into_placed`, review item
  1). Pinned: `paced_producer_tests_trim.rs::an_item_s_pictures_carry_its_mode_photo_or_video`,
  `frame_buf` `only_an_item_s_picture_carries_its_mode`,
  `program_max_tests.rs::a_picture_is_the_jobs_own_frame_and_layout`,
  sp-gpu `a_whole_picture_is_aspect_fitted_on_every_target`,
  `convert_tests.rs::an_image_is_one_picture_fitted_into_1080p_with_no_pad`.
- **Tests:** `split_sync_tests_still.rs` (5 s and 2 h holds, every sample
  once, the resume, past the end point), `pacer_tests_trim.rs`
  `a_photo_stands_on_the_grid_to_its_end_point_and_ends_naturally` (5 s and
  60 s through the producer and the pacer: one boundary a step, 0
  underruns, no early end), `presentations_tests_trim.rs` (the tap's part).

## The slideshow (#378)

Owner's ROZHODNUTÉ 11.12.2026 ("fotky afrika", 33 photos): per presentation,
automatic advance, a time per photo (5 s), a fade between photos (1 s), loop.

- **Settings:** V49 `playlists.slideshow` / `slide_ms` (5000) /
  `slide_fade_ms` (1000) / `slide_loop`, every row off
  (`sp_core::presentation_slideshow::Slideshow`: `checked` = a photo 1 s to
  1 h, the fade ≤ 5 s and shorter than a photo; `photo_ms` / `crossfade_ms`;
  `edited` = the page's row, Slovak refusals). `PUT
  /api/v1/presentations/{id}/slideshow {on, slide_ms, fade_ms, loop}` (whole,
  `deny_unknown_fields`, 400 with the refusal's text, 404, 204);
  `GET /api/v1/presentations/{id}` carries `slideshow`. Off = exactly the
  behaviour before.
- **What a tap plays:** `store::part_of` reads the slideshow: a photo's hold
  = `slide_ms` while on (else `STILL_MS`), every item's `Part::xfade_ms` =
  the presentation's fade, on or off (#392: "prelínanie" is the transition
  of EVERY switch, a hand tap too; auto advance decides only who switches;
  0 = a cut; `Slideshow::crossfade_ms`, the field's tooltip
  `FADE_TOOLTIP_SK`), and `Part::item` = the item's id. A change
  applies from the next item: what plays keeps its part.
- **The advance** (`PlaybackEngine::advance_slideshow`, `engine_play.rs`):
  ONLY the `Ended` arm of `handle_pipeline_event` calls it, after
  `pause_if_held`, before the end's own path. It plays
  `presentation::slideshow::next_after(id, part.item)`: the next item by
  `position` (an item not made yet passed over; the ended one keeps its
  place), the first again after the last with loop, `None` off / after the
  last / for an item removed meanwhile. A failed item (`Error`), a skip, a
  cut, a pause or a stop never advance; `select_next` stays `None`. An
  item's `Ended` that comes while a newer Play is unanswered
  (`pending_plays`) is the item a tap replaced: the `Ended` arm drops it
  first (`stale_end`), so it neither stops (`single`'s end) nor
  advances the tapped item (review round 2; #385 extends the same guard
  to a song's late end on every playlist kind). The play
  history is capped (`PREVIOUS_HISTORY_CAPACITY`): a show goes round all
  day. A photo reports the time it stands as its length (`Started`, the
  title clock: `paced_producer::reported_duration_ms`). A video
  or a sound plays to its end (its #376 end point), then the set goes on.
  A tap on any tile continues from it (its part names it); ▶ after a pause
  goes on with the same part (the photo stands the rest of its time).
- **The crossfade seam** (`playback/pacer_crossfade.rs`, inside ONE source,
  no new kernel): the pipeline that ended a presentation item, or got a
  Play of one (`NewPlay`), keeps the picture on the wall as the `Bridge`
  (`Pacer::end_scope(ScopeEnd::Ended | Replaced)` → `bridge_to_next` when
  `Part::bridges_a_switch`, `pipeline.rs`): the idle wait shows it
  (`service_idle`) for at most 30 boundaries, then the black as before (the
  picture let go). The next Play's `Pacer::arm_switch(&part)` (before its
  pre-roll, `pipeline_paced.rs`; an item's `arm_crossfade(xfade_ms)`, a
  song's `forget_switch`) turns a bridge STILL SHOWING into the `Crossfade`
  (never a picture from before a black: a stop, the last item, an expired
  bridge, review round 1); the pre-roll holds that picture instead of the black, and
  `emit_shown` blends each boundary's picture under it through the #251
  `FrameBlend` (`PacedSink::emit_blended` → the canvas fade, MAX's two
  quads) at `cross_weight_q8(boundary − the item's first boundary, fade)`:
  255 falling to 0. The weight runs on the BOUNDARY, never the picture's
  pts (an old 2 h photo has one picture a second). A picture of another
  size or stride crossfades too (#392, SNV walk 15.12.2026: a 1920×1080
  photo into a 1280×720 video cut to the video's dark first picture):
  `FrameBlend` carries the blended picture's own layout, the canvas fits
  each side on its own and MAX draws each at its own place
  (`pacer_crossfade_tests.rs`
  `no_slideshow_and_a_seek_cut_and_another_size_crossfades`,
  `program_output_tests_fhd.rs`
  `a_pair_blended_toward_a_picture_of_another_size_fits_it_on_its_own`,
  `program_output_tests_max.rs`
  `a_blend_toward_a_picture_of_another_size_offers_it_in_its_own_layout`;
  #251's next-frame blend keeps its same-size rule); a seek forgets both; `arm_crossfade(0)` holds a bridge and
  cuts (#391, below);
  the old picture is let go once the fade is over (a GPU ring slot). A
  pause during the fade shows the frozen picture plain (the fade's clock
  runs on). `pacing.crossfade_boundaries` on `/api/v1/ndi/health` counts the
  blended boundaries (the live gate's evidence, off program).
- **A hand switch never shows black (#391).** With the slideshow OFF a tap
  on another item used to put the pre-roll's standby black on the wall for
  the 4–6 boundaries the next photo's decoder takes to open (133–201 ms,
  112/112 plays at the 12.12. concert). Now a `NewPlay` whose part names a
  presentation item keeps the bridge (`Part::bridges_a_switch` = `item` set
  or a fade asked; a song never), and `arm_crossfade(0)` holds it through
  the pre-roll and CUTS at the new item's first picture (`cross_weight_q8(_,
  0)` = `None`). The natural `Ended` of an item bridges too (#392: its
  slideshow's fade, or a cut at 0). The review's rules:
  - the Play's `Pacer::arm_switch(&part)` (`pipeline_paced.rs`): an item
    arms the crossfade / cut, a song forgets every bridge (`forget_switch`),
    whatever was left;
  - `bridge_to_next` keeps the picture ON THE WALL: the item's last one,
    else (none of it shown yet: a second tap while the first item still
    opens, a tap right after a seek) the crossfade's old picture, else a
    seek's held one; a starved boundary of an item crossfading in shows that
    old picture too (`fill_starved`), and so does a seek before its first
    picture (`anchor_seek` keeps it as the hold), never black;
  - a Stop (single mode's end, the idle `Stop` arm and `Stopped`) and a
    decode error forget the bridge and the crossfade
    (`end_scope(ScopeEnd::Stopped)` → `forget_switch`): the wall goes black
    at once and neither holds the picture through a retry wait (the pacer's
    own last frame stays referenced until the next song's pre-roll, as
    before #391).
  `pacing.preroll_boundaries
  {black, held}` on `/api/v1/ndi/health` counts what each pre-roll boundary
  showed; `post-deploy-presentation.spec.ts` taps the second photo off
  program and requires `black` +0, `held` > 0 (the same pre-roll the wall
  would see). A song's change keeps its black pre-roll (a wider change, left
  to #392's baseline review).
- **From black, the item fades in (#392, SNV walk 15.12.2026).** With
  nothing kept up to crossfade from (single mode's `Stop` after a video's
  end, any Stop / failed open, a bridge that ran out, the pipeline's FIRST
  Play: no standby fill yet) a tap cut the item in at full level.
  `Pacer::arm_switch(&part)` now returns the fade the item takes FROM
  BLACK: its `xfade_ms` when no crossfade from a picture was armed, else 0
  (a crossfade, a cut, a song). `pipeline_paced` arms the switch BEFORE it
  spawns the producer and hands it the length:
  `DecodeProducer::fading_in_from_black` darkens the item's pictures over
  it from where the item starts (`nv12_fade`, the darker of it and the
  item's own fade-in, the sound untouched, a seek forgets it), and such an
  item decodes into RAM (`paced_producer::fades_its_picture`). Darkened
  pictures, never a pacer blend toward the black: inside a program
  transition window (a tap right after "Na program") the bus's Mix takes
  the sources' plain pictures and MAX's Fade has one weight, so a blend
  would ramp to full in the window and DROP when it ends. The pre-roll
  shows the black (counted black). Tests: `pacer_crossfade_tests.rs`
  `a_switch_with_nothing_on_the_wall_fades_the_item_in_from_black`,
  `paced_producer_tests_from_black.rs`.
- **An item's own transition (#392 gap 2).** V51 `presentation_items.xfade_ms`
  (NULL = the presentation's, 0 = a cut, up to 5000 = a crossfade): the
  switch INTO the item. `store::part_of` puts it on `Part::xfade_ms`
  (`Slideshow::item_crossfade_ms`: its own, else the slideshow's
  `crossfade_ms`; while the slideshow runs a PHOTO's stays under its time,
  `slide_ms − 1`, the rule `checked` gives the presentation's fade — a
  photo still fading in at its end hands the next one its raw picture, a
  jump), so a tap, the slideshow's advance, Previous and a replay all take
  it (the pacer and pipeline unchanged).
  `PUT …/items/{item}/transition {xfade_ms}` (null / left out = the
  presentation's; 400 past 5 s, strict body; 404 no such item), the listing
  carries `xfade_ms`. Page: the item row under the Player
  (`components/presentation_trim.rs`) has "Prechod do položky" (testid
  `presentation-trim-xfade`; empty = the presentation's, its placeholder
  names it, `sp_core::presentation_slideshow::item_transition_*`); a
  photo's row is that field and #392 gap 3's placement ("Prechod a
  prispôsobenie: …", opened by the tile's ⋯
  "Prechod", `presentation-item-transition`; a video's ⋯ "Strih a prechod").
  Spec `e2e/presentation-trim.spec.ts`, tests
  `api/presentations_tests_transition.rs`, `db/mod_tests_v51.rs`.
- **A video item's held end (#392 gap 5).** V52 `presentation_items.end_hold`
  (0 = black, as before): `PUT …/items/{item}/end {hold}` (400 for a photo:
  it stands until the next tap anyway; 400 for a sound: its picture is
  black), the listing carries it, `Part::hold_end` from `part_of`. At its
  natural end, when nothing plays next by itself (the slideshow's advance
  comes first), in ANY mode but Loop (which plays it again; Continuous
  selects nothing for a presentation and held the picture with no pause,
  review of 0.113.0) the engine PAUSES it (`engine_play.rs::hold_at_end`,
  `PlayEvent::SceneOff`, no Stop); the pipeline's `end_scope(Ended)` keeps
  its last picture as a bridge that never runs out (`HELD_BRIDGE`) until a
  Play or a Stop. The review's rules:
  - **the held picture is WHOLE**: its picture never fades out
    (`Part::picture_gain`, the decoder's `gain_at`), its sound still does
    (`Part::gain`); with the 1 s default fade the bridge was the fade's
    near-black last picture;
  - **a Play holds its end only where the end WILL hold** (review round 2:
    a hold that does not happen cut from the whole picture to black):
    `begin_item` clears `hold_end` in Loop, `handle_play_item`'s
    `end_that_holds` with a slideshow item after it (`next_after`; an
    unreadable slideshow keeps the hold). Decided at the Play, because the
    decoder fades the picture as it plays: a slideshow change in the
    middle of the item counts from its next Play. The MODE is read again at
    the end (`hold_at_end`: Loop always replays, the operator's latest
    choice wins), so a switch Single → Loop in the middle of an item that
    holds replays it from its WHOLE last picture (no fade-out), and Loop →
    Single goes black after the faded one: both rare, accepted (review
    round 4). Every item Play derives from the STORED choice (review round
    3): a tap / the advance / the held replay (`part_of`), Previous
    (`item_part`), and a resume after a pause (`with_stored_hold`: `pp.part`
    keeps the DERIVED hold, which `hold_at_end` reads, so the decoder and
    the end agree); Loop's `ReplayCurrent` (`mod.rs`) reuses `pp.part` with
    no stored read, right only because `begin_item` clears the hold in
    Loop. A sound stored to hold never does (`part_of`);
  - **`PlaylistPipeline::held_end`** (`engine_play::HeldEnd`: `No` /
    `AtStart` / `Sought`; `mark_held_end`, cleared by every Play in
    `begin_play`): the resume point is the item's start point, also when
    the end came inside a #215 transition hold (`pause_if_held` first,
    then `mark_held_end`; a resume at its end ended it again);
  - **a seek while held** moves the resume point in the engine
    (`seek.rs`: the pipeline is idle after the end, no `Seeked` comes),
    sets `Sought` and tells the bar;
  - **▶ plays the item as it is NOW** (`held_replay`: `part_of` read
    again, from the new start point unless `Sought`, never told by the
    value: a seek may land on the old start).
  Page: the video row's "Na konci podržať posledný obrázok"
  (`presentation-trim-hold`; its label is the 44 px target, no checkbox for
  a sound, `TrimItem::sound`). Tests: `tests_slideshow.rs`
  (`a_held_end_*`, `a_seek_while_held_*`, `play_after_a_held_end_*`,
  `an_item_that_ends_inside_a_transition_hold_*`,
  `an_end_that_will_not_hold_fades_its_picture_out`,
  `a_seek_to_the_old_start_while_held_*`, `a_held_seek_is_told_*`,
  `a_resume_derives_the_hold_*`, `previous_holds_an_end_*`), sp-core
  `a_held_end_fades_its_sound_out_but_never_its_picture`, the decoder's
  `a_held_end_keeps_its_picture_whole_while_its_sound_fades_out`,
  `pacer_crossfade_tests.rs`
  `an_item_that_holds_its_end_keeps_its_last_picture_until_a_stop`,
  `presentations_tests_transition.rs` (`a_videos_end_is_set_listed_and_played`,
  `a_sounds_end_holds_nothing`, `a_sound_stored_to_hold_plays_without_holding`,
  `a_photos_own_transition_stays_shorter_than_its_slideshow_time`),
  `mod_tests_v52.rs`, the trim spec (a sound's row, the phone's targets).
  Live check (0.113.0, #392 comment 7707260207): an own presentation, a 6 s
  testsrc2 clip uploaded through the parts API, played OFF program by
  `play-video`, the mean luma of `/api/v1/playback/{id}/preview.jpg` sampled
  each second — held ≈ 127 and `Paused` after the end, not held 79 → 1.3 then
  `WaitingForScene`. The first preview read can be a body that is no JPEG
  (catch it). No presentation DELETE route: remove the item, then
  `DELETE /api/v1/playlists/{id}`.
- **Page** (`components/presentation_slideshow.rs`, under the tiles):
  "Automaticky prepínať" · "čas na fotku" s · "prelínanie" s · "dookola",
  each change one PUT (no button), one in flight and the newest waiting one
  next, each given up after 10 s, and for 5 s after a save the 2 s read
  may not put an older value back (then the stored value wins again, read
  once more); a field per `Memo`, so a save or the read never re-sets the field
  being typed into; a refused time stays typed with the reason beside it.
- **Tests:** sp-core `presentation_slideshow_tests.rs`;
  `presentation/slideshow_tests.rs`, `api/presentations_tests_slideshow.rs`,
  `db/mod_tests_v49.rs`, `playback/tests_slideshow.rs` (the engine: each
  natural end plays the next, the loop, no loop stops, a failure never
  advances), `pacer_crossfade_tests.rs` (bridge, pre-roll hold, the falling
  weight, a 1 fps photo, cuts); mock `e2e/presentation-slideshow.spec.ts`
  (`/__mock/presentation-ended` models the engine's advance; desktop +
  phone); live `post-deploy-presentation.spec.ts` "photos stand, and a
  slideshow at 3 s …" (NowPlaying read from `/api/v1/ws`, off program).

## The page's view rules (deep review, 8.12.2026)

- The rules live in `sp_core::presentation_view` (sp-ui has no test job):
  `thumb_url` carries `?v=<video id>` (an item id is reused, the picture is
  cached a day), `now_of` (Plays / Air / Paused), `current_item` (the tile
  last tapped when it still carries the playing video — one file twice is
  ONE video, two tiles), `step_target` (⏮ / ⏭ from that tile).
- Tiles are a keyed `<For>` (key = the whole item): a poll that changes an
  import's state never rebuilds an unchanged tile (an open rename keeps its
  focus, a drag its target). Drag / move work on item ids, never indices.
- Picking another presentation clears the view first: no tile of the old
  one asks the new one for a thumbnail or plays.
- `thumb::ensure` gives an ffmpeg run `MAKE_TIMEOUT` (30 s), so a hang never
  holds `MAKING` for the next tile.

## Android "Zdieľať → SongPlayer" (Web Share Target)

- The share POSTs whole files, and Cloudflare caps a body at 100 MB, so the
  SERVER never takes it. `sp-ui/sw.js` (scope `/`) answers only `POST
  /share-target`. It keeps the files in Cache Storage `sp-share` and
  redirects 303 to `/prezentacie?share=1`.
- `components/share_inbox.rs` + `share_inbox.js` (callback API: sp-ui has
  no js-sys / wasm-bindgen-futures) offer the files to the picked
  presentation, and the app's upload queue (`Uploads::send`, #377) sends them.
- `manifest.webmanifest` is linked `crossorigin="use-credentials"`: behind
  Cloudflare Access a cookie-less manifest fetch gets the login page.
- A service worker needs a secure context: it registers on https
  (sp.newlevel.media) and on localhost (the app window, the mock E2E),
  never on `http://resolume-snv:8920`. The registration failure is caught.
- `e2e/presentations.spec.ts`: a page `fetch` POST to `/share-target`
  answered by the worker (`opaqueredirect`), then the banner.
