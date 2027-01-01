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
  - "crates/sp-server/src/db/migration_v55.rs"
  - "crates/sp-core/src/web_page*.rs"
  - "e2e/presentation-web*.spec.ts"
  - "crates/sp-server/src/web_host/**"
  - "crates/sp-server/src/api/web_page*.rs"
  - "crates/sp-server/src/playback/page_producer*.rs"
  - "crates/sp-server/src/playback/media*.rs"
  - "sp-ui/src/components/web_page_view.rs"
  - "sp-ui/web_page_view.js"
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

The full text of this rule is in `.claude/rules-reference/presentations.md`, which is not loaded automatically: before you change this area, grep that file for the topic, or take the line number from the index, and read that section there.

## Index of the full text (line number: section)

- 9: A presentation = a playlist of kind `presentation`
- 14: **Queues:** `db::queue_row!` carries `presentation::not_presentation_item!`, so no song worker (lyrics, stems, dub, upgrade, metadata)…
- 19: **What a file is** comes from ffmpeg's own `-i` description (`probe::classify`, no ffprobe on the box): a still-image codec with no audio…
- 30: **Conversion** (`convert`): H.264 with no rotation copied (a copy keeps a phone's rotation tag, which Media Foundation ignores), other…
- 50: **ffmpeg is a heavy child** (`import::ContainedFfmpeg`): ONE import at a time (`ONE_IMPORT`), NEVER in the heavy slot — an operator waits…
- 63: **Upload in 8 MiB parts** (`upload::Uploads`; Cloudflare caps a body at 100 MB): start → each part at its index (exact length, any order, a…
- 71: A file sent whole waits for its import ON DISK (#384)
- 84: The files go one after another (#372)
- 92: The queue is the APP's, not the page's (#377)
- 109: **Import** (`import`): id `up` + 9 hex of the file's sha256 (11 chars, the cache layout's id shape; the same file twice = one video row…
- 119: **Playing** (ROZHODNUTÉ, owner 7.12.2026: "1"): a tap plays the item OFF program through the existing `POST…
- 135: **Thumbnails** (`thumb.rs`, the page redesign): `GET /api/v1/presentations/{id}/items/{item}/thumb` = one JPEG of the made video…
- 144: **The seek bar's pictures** (#380, `scrub.rs`, routes `api/scrub.rs`), of ANY video row, songs too: `GET /api/v1/videos/{id}/scrub/{strip}`…
- 163: UI layout (owner 8.12.2026, mockup `docs/mockups/presentations-v1.html`, approved; the whole web follows #248's v2):
- 172: **UI** `/prezentacie` (tab "Prezentácie", class event-prep): the shared `PlaylistPicker(kinds=["presentation"])`, a tap plays, ↑/↓/✕, files…
- 178: **Mock:** `/api/v1/presentations*` in `e2e/mock-api.mjs` (kind from the file name's extension; the item appears at `done`)…
- 183: An item's start, end and fade (#376)
  - 190: **The path:** `sp_core::presentation_trim` (`Trim` = the points, `Part` = points + fade; validation, the end rule, the gain, the page's…
  - 197: **Start:** the open begins at the point (the Play's start position), never play-then-seek.
  - 202: A tap, pause or stop acts during that search
  - 208: A picture stands until the next one.
  - 219: The next picture lands on the grid (#381).
  - 227: **End:** the decoder takes the first picture at or past the armed end point for the video's end and cuts the sound at its sample, so…
  - 233: A seek never skips a boundary (#392, SNV walk 15.12.2026: ONE black picture on MAX after a paused seek).
  - 245: Seek, pause, resume (the rule):
  - 252: **Fade:** `Part::gain(position, played from, file end)`, the same function for each picture's time and each sample's, so they cannot drift.
  - 275: **A cut sound** (a seek, a resume, an end point) fades over 10 ms at least (`EDGE_FADE_MS`), also with fade 0: a step in the middle of a…
  - 280: **No item named** (a page opened before #376, ⏮ on the Dashboard's Player): the first item of that video.
  - 282: **The bar while paused** (#380): the pipeline reports the picture a pause holds (`PipelineEvent::PausedOn`) and a paused seek's landing is…
  - 286: **API:** `PUT …/items/{item}/trim {start_ms, end_ms}` (both replaced), `PUT …/items/{item}/fade {fade_ms}` (≤ 10 000); 400 for a picture.
  - 288: **Page** (`components/presentation_trim.rs`): the "Strih" row inside the Player, under its transport (the Player's children), for the tile…
  - 296: A save never rebuilds what is under the finger:
  - 310: **Tests:** `split_sync_tests_part.rs`, `pacer_tests_trim.rs` (through the pacer: what each boundary puts out)…
- 316: A photo stands (#378)
  - 318: **The part:** `store::part_of` gives a picture `Part { trim: end = its hold, fade 0, still: true }`: the hold is `convert::STILL_MS` (2 h…
  - 326: From the one picture at 0 the held steps go out at the 30 fps fallback (1 fps is under the steps' 10 fps floor), the second of silence with…
  - 332: An old 2 h file plays the same part: its own pictures to the end point.
  - 333: #392 gap 3: Fit / Fill / Stretch per item.
  - 376: #388: a photo is placed WHOLE on every target
  - 393: **Tests:** `split_sync_tests_still.rs` (5 s and 2 h holds, every sample once, the resume, past the end point), `pacer_tests_trim.rs`…
- 399: The slideshow (#378)
  - 404: **Settings:** V49 `playlists.slideshow` / `slide_ms` (5000) / `slide_fade_ms` (1000) / `slide_loop`, every row off…
  - 413: **What a tap plays:** `store::part_of` reads the slideshow: a photo's hold = `slide_ms` while on (else `STILL_MS`), every item's…
  - 420: **The advance** (`PlaybackEngine::advance_slideshow`, `engine_play.rs`): ONLY the `Ended` arm of `handle_pipeline_event` calls it, after…
  - 439: **The crossfade seam** (`playback/pacer_crossfade.rs`, inside ONE source, no new kernel): the pipeline that ended a presentation item, or…
  - 468: A hand switch never shows black (#391).
  - 498: From black, the item fades in (#392, SNV walk 15.12.2026).
  - 516: An item's own transition (#392 gap 2).
  - 536: A video item's held end (#392 gap 5).
  - 603: **Page** (`components/presentation_slideshow.rs`, under the tiles): "Automaticky prepínať" · "čas na fotku" s · "prelínanie" s · "dookola"…
  - 610: **Tests:** sp-core `presentation_slideshow_tests.rs`; `presentation/slideshow_tests.rs`, `api/presentations_tests_slideshow.rs`…
- 620: The page's view rules (deep review, 8.12.2026)
- 635: Android "Zdieľať → SongPlayer" (Web Share Target)

<!-- rules-split 529e4954 0a7bf85a 5b793339 9ce6bc9e 14a95b7c 35fb40ba 7279b54c b87df4bb 9c12f8e7 e019d12b 9a5b6bab a1f94923 848f6d63 8df91246 f95162d2 bc8dddbb ebb6b053 32262eec df145ce5 cfd739fa -->

## Newest sections, in full

## The slideshow (#378)

[… the earlier parts of this section are in the reference file]

- **From black, the item fades in (#392, SNV walk 15.12.2026).** With
  nothing kept up to crossfade from (single mode's `Stop` after a video's
  end, any Stop / failed open, a bridge that ran out, the pipeline's FIRST
  Play: no standby fill yet) a tap cut the item in at full level.
  `Pacer::arm_switch(&part)` now returns the fade the item takes FROM
  BLACK: its `xfade_ms` when no crossfade from a picture was armed, else 0
  (a crossfade, a cut, a song). `pipeline_paced` arms the switch BEFORE it
  spawns the producer and hands it the length:
  `DecodeProducer::fading_in_from_black` darkens the item's pictures over
  it from where the item starts (`Held::at_gain`, the darker of it and the
  item's own fade-in, the sound untouched, a seek forgets it). Darkened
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
  (spsnv.newlevel.media) and on localhost (the app window, the mock E2E),
  never on `http://resolume-snv:8920`. The registration failure is caught.
- `e2e/presentations.spec.ts`: a page `fetch` POST to `/share-target`
  answered by the worker (`opaqueredirect`), then the banner.

## A web page is an item (#415)

- An item with V55 `web_page_id` IS a page. Its `item_kind` column reads
  `image` (the CHECK has no `web`), so never read that column: splice
  `store::item_kind!()`, and `store::is_a_file!("<videos id>")` (or
  `is_web_page`) into whatever opens, downloads or converts a file.
- `web_host::available()` is the one switch for "this server can show
  pages": the dashboard's add button, a page's `ready`, play-video and the
  slideshow's `next_after`. It is `cfg!(windows)`, so a test on Linux sets
  `web_host::tests::SHOWS_PAGES` in its own thread.
- A page plays through `playback::page_producer`, not a decoder: it never
  ends, has no place to seek to, and its pictures wait as long as its sound
  is buffered (`SOUND_TARGET_S`, at most `SOUND_MOST_S` = the longest line of
  pictures), and one slot in `page_pictures`. That slot is not taken off the
  line: measured on Windows, the sound then came 1 to 2 slots after its
  picture. Change one and the lip sync goes. `PlaybackEngine::seek` leaves
  a playing page alone.
- The producer never waits for the graphics card: `page_pictures` reads on a
  thread of its own, or a stall of the card is a gap in the sound. The
  producer's ask starts each read. Give the reader no clock of its own: at
  25 ms it beat with the page's 60 a second, and the motion was uneven while
  no slot was late.
- A download, a 204 or a navigation given up leaves the old page in the
  browser, and CEF reports that one as loaded. `Loaded` without a `Committed`
  since the address changed is `Failure::NotAPage`, never the program's page.
- A page on the wall is taken off only by a failure, never for slowness: its
  60 s count only until its document came. `Event::Committed` (never for
  Chromium's error page) says that it did; `Feed::for_program` gives nothing
  painted before it, since CEF paints white or the error page there. A view
  of the page in the dashboard does show that (`Feed::shown`).
- A page is live per presentation, but in ONE hand, and an input to any other
  is refused. Only a person's click takes it from another page (the view's
  `?click=true`, the API's `open`); a view that follows the program or joins
  again waits for it (`{"type":"waiting"}`). The page's open views keep the
  hand (`InHand`); the last one's close frees it at once, its broken line
  after `REJOIN_MS`. The API's `open` holds it for a minute.
- A page is allowed to ask (a message box, a file) only while a view of it is
  open: a page on the program must never stand still for a question nobody
  sees. So every end of a view, also a broken line, cancels what is open. The
  numbers a view gets are SongPlayer's own; the host's start again with each
  host, and a late answer would hit another question.
- CEF calls that end a question (`Pending::answer`) can bring the next one or
  the page's end on the same stack: never call one with a lock held.
- HTML5 drag and drop inside a page does not work: `start_dragging` is not
  written, so CEF gives it up. Marking a text and dragging a slider are plain
  mouse input and do work.
- `web-profile` holds every login of every page and has no part per page, so
  signing out is all or nothing: the host ends, exactly that folder goes.
- CEF (352 MB) is fetched as soon as any item is a page, not at the first
  play. That is a background job (`Job::WebBrowser`); a page that is loaded
  never asks the hold. After a wrong checksum nothing is fetched until
  SongPlayer's next start.
- The browser's one way to the network is `web_host/proxy.rs`: it looks a
  name up once per connection, judges it and dials that very address. Never
  give the browser another way (a bypass list, a check before its own lookup):
  WebSockets pass every CEF request callback. WebRTC's UDP does not use it.
  It serves only processes of the host's Job object.
- A page of a program on the same PC (PP's quiz, `http://127.0.0.1:8777/live`)
  is taken only when its own address says `127.0.0.1` or `localhost` with a port
  from 1024, never 8920 (`web_address::local_program`). The proxy then lets
  exactly that port in until the host ends. Never widen it to names or to the
  PC's LAN addresses: a foreign page could lead there.
- `sp-web-host/lib/libcef.lib` belongs to the pin in `sp_web::bundle`: a new
  pin needs its own copy (`web-host.yml` compares them).
  `cef-pin.yml` compares the pin with OBS's newest release every month and
  opens an issue; a new branch needs its end of support in `SUPPORT_ENDS`
  (`scripts/cef_pin_check.py`).
- One plain letter or digit goes to the page as a key press, so its shortcuts
  hear it; all other text is committed (`protocol::stroke`), because the PC's
  keyboard layout has no say in it.
- A cut away pauses a page and an NDI item like any other, but they go on by
  themselves when their presentation is back (`live_item_goes_on`); one the
  operator paused, and a file, wait for ▶ (#378). They have no `videos.song`
  on purpose: the wall shows no title for them, the dashboard their item's.
- Log a page's host, never its address (vdo.ninja carries the room's
  password in it).
- The installer brings `sp-web-host.dll`, never a file of CEF.
- SongPlayer runs in the HIGH class, where even `THREAD_PRIORITY_LOWEST` is
  11, above Arena's 8. Only the background mode (`sp_web::win::in_background`)
  goes below it, and only around the JPEG: never while the page's texture is
  held, or the page host waits too. All views share one thread
  (`WebHost::eyes`).
- What the two do together on Windows is tried by
  `examples/web_host_selftest` in `web-host.yml`, never by `Build (Windows)`.
- A CEF handler method that is not written is not CEF's own default: the `cef`
  crate answers with zero, which for `on_before_resource_load` cancels every
  request.
- The largest page is 2560×1440 (#415): Arena's compositions are 2580 points
  wide at SNV and 1792 at PP, so a 4K page would only cost memory traffic. A
  new page is 1920×1080.
- A page's zoom is its device scale factor (`sp_web::zoom`), not Chromium's
  zoom, which all pages of one host name would share.
- A page's own CSS is an adopted style sheet (`sp_web::css`), given at the
  document's start and again at its end; a `<style>` element would need the
  page's content policy to allow it.
- An edit reaches a loaded page through the client's read of `web_pages` each
  second, never through a call in a handler. A read that began before a page
  was opened or changed says nothing about it (`Pages::read_begins`).

## A computer over NDI is an item too (#415)

- V56 `ndi_input_id`, kind `ndi`, the same rules as a page's: splice
  `store::item_kind!()` / `is_a_file!`, never read the `item_kind` column.
- It plays through the page's `PageProducer`; `playback/ndi_item.rs` only fills
  its `Feed` and its picture slot, on a thread of its own that makes every
  SDK call. Never call the SDK from the producer: a create or a destroy takes
  ~0.5 s.
- The sound is asked for by the time that passed, not by the ask: the producer
  asks every 5 ms while it waits for the first picture.
- The computer away = the last picture stands (no black), and the Player says
  "Čaká sa na …". That is no fault and is retried by the SDK itself.
- A source listed at a Dante address (`ndi_discover`) is not offered and not
  received, also when it moves there while it plays: the SDK takes a source by
  name alone, so the address cannot be chosen (owner, #357).
- A paused item (also one that was cut away from) asks for nothing, so its
  thread looks at the NDI runtime by itself (`REST`) and disconnects after
  `LET_GO`. A receiver held there blocks the runtime's change to a new address,
  and `SP-program` with it.
- With `vban` its sound is a VBAN stream's (`playback/vban_in.rs`, UDP, 48 kHz
  PCM only); without a source it is that sound over black. A port has ONE
  socket for all its items: a paused item keeps its place there, and a socket
  of its own would leave the item on program silent.
- With `dante` (#449) its sound is what arrives on the Dante device's receive
  channels `MUSIC L` / `MUSIC R` (`playback/dante_in.rs`): dstack's Windows
  output "Speakers (dsend)", or whatever dcontroller patches there. Never rename
  them or the TX `01` / `02`: the patches go by name. An unpatched channel gives
  zeros, so "neprichádza" is read from the channel's status, not from its sound.
  A presentation whose ONLY item is such a sound without a picture starts it on
  a cut (`lone_sound_starts`), the one exception to "nothing starts by itself":
  after a restart its sound icon would play silence. Paused by hand, it waits.
- `LiveNdi` is one per Play and is held by `NdiHealthRegistry::set_ndi_item`;
  an edit reaches it through the PUT handler at once.
