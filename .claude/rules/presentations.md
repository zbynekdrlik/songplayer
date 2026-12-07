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
  audio = image, any other video stream = video, an `(attached pic)` is no
  video (an MP3's cover), audio alone = audio, nothing readable = refused.
- **Conversion** (`convert`): H.264 copied, other video one libx264; every
  sound `loudnorm=I=-14` into 48 kHz stereo FLAC, silence when none; an MP3
  gets a black 1080p picture of its length; an image = a **2 h still at 1
  picture a second** (`STILL_MS`, `-g 60`) so it stays on program until the
  next click with no engine change.
- **Upload in 8 MiB parts** (`upload::Uploads`; Cloudflare caps a body at
  100 MB): start → each part at its index (exact length, any order, a resend
  rewrites, written in place into `<data dir>/uploads/<uid>.part`) → done
  (every part, optional sha256 — the browser sends none); idle 1 h = swept.
  The part route has its own `DefaultBodyLimit` (8 MiB + 1 KiB).
- **Import** (`import`): id `up` + 9 hex of the file's sha256 (11 chars, the
  cache layout's id shape; the same file twice = one video row, two items),
  temps `pres-<id>.importing-{video,audio}` in the cache, renamed when both
  are made, removed on every path, the upload deleted. It runs AFTER the 202
  (`api/presentations.rs::run_import`); its state (`importing` / `failed` +
  reason) is listed on `GET /api/v1/presentations/{id}` `imports`.
- **Playing** is the existing `POST /api/v1/playlists/{id}/play-video` (a
  presentation's video belongs to it and is normalized); pause / seek are the
  shared Player's.
- **UI** `/prezentacie` (tab "Prezentácie", class event-prep): the shared
  `PlaylistPicker(kinds=["presentation"])`, a tap plays, ↑/↓/✕, files
  (`accept="image/*,video/*,audio/*"`, a phone's camera roll), a YouTube
  link, the shared Player; read again every 2 s.
- **Mock:** `/api/v1/presentations*` in `e2e/mock-api.mjs` (kind from the
  file name's extension; the item appears at `done`), `/__mock/presentations`
  + `/__mock/presentations-reset` (also removes their playlists from the
  shared fixture). Spec `e2e/presentations.spec.ts`.
