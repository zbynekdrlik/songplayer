---
paths:
  - "crates/sp-server/src/presentation/**"
  - "crates/sp-server/src/api/presentations*.rs"
  - "crates/sp-server/src/db/migration_v47.rs"
  - "crates/sp-server/src/db/mod_tests_v47.rs"
  - "sp-ui/src/pages/presentations.rs"
  - "e2e/presentations.spec.ts"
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
  a black 1080p picture of its length; an image = a **2 h still at 1
  picture a second** (`STILL_MS`, `-g 60`, held by `tpad=stop_mode=clone`
  THEN `fps=1` — never `-loop 1`, which only image2 has, so a GIF failed;
  and never `fps` before `tpad`: with one input picture it emits nothing,
  ffmpeg writes a file with NO picture and exits 0 (measured 6.1, review
  round 2). The import reads the made video back through ffmpeg and fails
  when it has no video stream) so it stays on until the next click with no engine change. The
  post-deploy gate plays the still OFF program (the pipeline decodes it);
  ON program its effect on the audio fault ledger (one picture a second
  hands the pacer a second of audio at a time) is read live on SNV after
  the first deploy — #362's checklist line, never assumed.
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
- **The page sends one file after another (#372)**: ONE page queue
  (`send_files`), each file's upload starts after the one before answered
  `done`, so the items land in the order the files were picked or shared
  (in parallel they landed in the order they FINISHED; a later pick goes to
  the back of the queue). The server keeps that order because each
  import's task takes the fair `ONE_IMPORT` lock long before the next
  file's parts are up. Mock knob `/__mock/presentations-part-delay {name,
  ms}` (cleared by the reset) holds one file's parts.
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
  /api/v1/program/cut`, the program control's route, its 409 reasons in
  Slovak); an item already playing off program goes on, now on the wall,
  and from then a tap plays on the wall. NOTHING starts an item by itself:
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
  presentation, and the page's own `send_files` (8 MiB parts) sends them.
- `manifest.webmanifest` is linked `crossorigin="use-credentials"`: behind
  Cloudflare Access a cookie-less manifest fetch gets the login page.
- A service worker needs a secure context: it registers on https
  (sp.newlevel.media) and on localhost (the app window, the mock E2E),
  never on `http://resolume-snv:8920`. The registration failure is caught.
- `e2e/presentations.spec.ts`: a page `fetch` POST to `/share-target`
  answered by the worker (`opaqueredirect`), then the banner.
