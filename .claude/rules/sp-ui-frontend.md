---
paths:
  - "sp-ui/**"
  - "e2e/mock-api.mjs"
  - "e2e/settings-*.spec.ts"
  - "e2e/lyrics-follow.spec.ts"
  - "crates/sp-core/src/lyrics_follow.rs"
  - "e2e/player-known-state.spec.ts"
  - "crates/sp-core/src/player_view.rs"
  - "crates/sp-core/src/player_view_tests_status.rs"
  - "e2e/playlist-status.spec.ts"
  - "e2e/player-paused.spec.ts"
  - "e2e/dashboard-selector.spec.ts"
  - "e2e/shell.spec.ts"
  - "e2e/program-bar.spec.ts"
  - "e2e/overview.spec.ts"
  - "crates/sp-core/src/shell*.rs"
  - "crates/sp-core/src/scrub*.rs"
  - "e2e/player-scrub.spec.ts"
---

# sp-ui / e2e mock gotchas

The full text of this rule is in `.claude/rules-reference/sp-ui-frontend.md`, which is not loaded automatically: before you change this area, grep that file for the topic, or take the line number from the index, and read that section there.

## Index of the full text (line number: section)

- 5: `sp_core::models::Video` has required (non-`Option`) bool fields — mock
- 29: Vertical faders: 0 at the BOTTOM — drag them with the real mouse at ≥ 1600×1000
- 37: A `spawn_local` poll loop must read page-owned signals with `try_*`
- 48: `<For>` keyed on `id` alone goes STALE after an in-place refresh
- 72: A wide `<table>` inside a fixed-width card paints over the NEXT card and steals its clicks
- 89: Root `cargo fmt` / `cargo clippy` do NOT check `sp-ui` or `src-tauri`
- 114: Layout-stable cards: reserve space, never conditionally render a container above other content
- 127: Status badges only where actionable
- 138: Dashboard = one playlist SELECTOR + ONE work area (#165), not a grid of cards
- 162: A helper returning `impl IntoView` from a `&T` borrow fails E0515 inside `<For>`
- 179: #184 round G2 — the strip edits the memory of ITS item's kind (SUPERSEDES G1's active kind)
- 204: #184 round G — ONE `LiveMixer` (SUPERSEDES the two-adapter split below)
- 224: The modern Mixer component (#181 D2) — ONE presentational widget + thin adapters
  - 230: `components/mixer.rs::Mixer`
  - 239: `components/mixer_channel.rs::MixerChannel`
  - 249: The pure preset/fader math lives in `sp_core::mixer_model`, NOT in sp-ui.
  - 258: **The adapter** (thin, owns the API wiring) is ONE: `components/live_mixer.rs::LiveMixer`, rendered by `player.rs` on every page (the #184…
- 265: One capability = one component on every page (#194)
  - 274: The playback surface is `components/player.rs::Player(playlist_id)`
  - 287: Testid convention: `<component>-<part>`, set INSIDE the shared component, NEVER injected by the caller.
  - 294: Slovak is the ONE operator-UI language
  - 299: On/off-program is the playlist's WS state
  - 306: The shared row / chips / import contracts (#194 round 2)
    - 311: `components/song_row.rs::SongRow`
    - 320: `components/status_chips.rs::StatusChips`
    - 326: The label/tone vocabulary is PURE, in `sp_core::status_chip`
    - 345: `components/import_box.rs::ImportBox`
  - 350: Two round-2 CI traps (learned #194 r2)
  - 368: Cross-page review checklist (run for every lane that touches `sp-ui`)
- 382: A live data tick must update TEXT ONLY — never re-create a child component (#194)
  - 390: Rule 1 — a slot closure re-runs on every dependency it READS; read only Memos
  - 421: Rule 2 — every draggable control needs a pointer DRAG GATE
  - 458: Rule 3 — a real-user interaction spec MUST run with the mock TICKING
- 472: The final #194 shared component set (round 3c) — this IS the reality
  - 494: `PlaylistPicker` — one chooser + one selection state (#194 r3c)
  - 511: `LyricsView` — ONE tappable lyrics surface everywhere (#194 r3c)
    - 520: It renders the song's `LyricsTrack` (from `api::get_video_lyrics`) as `<li>` `.lyr-line` buttons; the CURRENT line is highlighted by a…
    - 526: Inputs: `playlist_id` (the Player passes it — the current video + seek target come from `store.now_playing[playlist_id]`) OR `video_id`…
    - 529: Reactivity: `effective_vid` is a `Memo` so the fetch Effect re-runs only when the video changes (never per tick); the `<ol>` is built…
    - 533: Rendered in the `Player`'s lyrics slot (`.player-lyrics`) on Dashboard, Live and Dabing (a dub's subtitles are just its `LyricsTrack`), and…
    - 537: LyricsView auto-follows the active line — panel-only scroll (#184 round F)
      - 543: An `Effect` on the `current_idx` Memo (plus a `follow_resume` bump, plus `list_ref.track()` on a `NodeRef<Ol>` of the `<ol>`) finds the…
      - 561: NEVER `scroll_into_view`.
      - 563: `wheel` / `touchstart` / `pointerdown` on the scroller pause follow for `FOLLOW_PAUSE_MS` (5 s, `follow_paused`; the timestamp is a…
      - 571: The pure rules live in `sp_core::lyrics_follow` (workspace-tested and mutation-gated; sp-ui has no unit-test job).
      - 576: Proof: `e2e/lyrics-follow.spec.ts` (chromium).
    - 583: LyricsView is a 4-way fetch state, and 204 = empty NOT error (#198 items 3 + 9)
    - 604: The slovak-only gate is a DENYLIST, positive gate deferred (#198 item 4)
  - 616: One operator language: Slovak (the `slovak-only.spec.ts` gate, #194 r3c)
- 626: Navigation tabs are part of the Slovak-only surface (#194 round-3c review)
- 633: #200 — the drag gate commits on RELEASE; every drag control needs a REAL-pointer spec
- 656: Off-program pipelines: the Player label is NOT proof of playback (post-deploy specs)
- 664: Transport vs program: the toggle follows the pipeline, the badge follows the program (#201, #225)
  - 668: The play/pause toggle (`player-playpause`) reads `NowPlayingInfo.transport`
  - 676: The on/off-program badge (`player-program-badge`) reads the WS `state`
  - 690: Server: `ServerMsg::PlaybackStateChanged` carries `transport: TransportState` (`#[serde(default)]` = `Idle`), filled by the engine from the…
  - 697: Round 2 (#201) closed the on-connect-replay limit — the replay now carries the RAW transport, so a reload / late-socket / second-tab…
- 729: The Player never claims a state it was not told (#225)
  - 735: The store knows what it was told.
  - 740: The rules are pure, in `sp_core::player_view`
  - 754: **The mixer slot** matches the view `Memo` (Rule 1): `Song` → the `LiveMixer`, `Idle` → `player-mixer-idle` "Mixér — nič nehrá", `Pending`…
  - 758: **Specs:** `e2e/player-known-state.spec.ts`.
  - 766: Box specs: "a song arrived" = the title is neither "Nič nehrá" nor "Načítavam…"
  - 769: What a socket told dies with it
  - 785: Mock E2E against the old dist proves the RED
  - 790: Assert a transient read-out from the recorded log, not by polling it.
  - 798: `selection::states_known(&[], np)` is TRUE
- 808: The Player mixer slot renders from `mixer_controls`, and `store.dabing` is app-wide (#184)
- 831: The seek bar holds the committed target until the live position catches up (#184)
- 862: #380 scrubbing: the seek row, its pictures, the Player's keys
  - 868: **One seek per gesture.** A drag sends its last place at the release. ±10 s and the arrow keys add up from the place SHOWN (from the live…
  - 873: The pointer is read by us
  - 879: A song change ends the drag
  - 880: **The pictures:** `<img>`s of `GET /api/v1/videos/{id}/scrub/{strip}` (`presentations.md`), asked for only while the bar is held, one at a…
  - 884: **The paused picture** (`Seek::picture`): after a seek made on THIS page while paused, over the preview's box; gone at play, at a song…
  - 888: Left while something is on its way
  - 893: **Keys:** one `keydown` listener on the window, there as long as the Player.
  - 900: **Space never cuts:** `CutButton` cancels its keyup on every page.
  - 901: `e2e/player-scrub.spec.ts`: mouse, touch (CDP `Input.dispatchTouchEvent`) and keys with the mock ticking.
- 907: Running the mock E2E locally for a JS-only sp-ui change (no trunk build)
  - 946: An old-dist run proves only the RED when the lane changes Rust UI semantics (#225 review round 3).
- 957: Every Settings field carries an autofill hint (#244)
- 969: A `>` inside an unbraced attribute value ENDS the tag (#242 review)
- 982: A `<select prop:value>` is set before its options mount: every option carries `selected` (#233)
- 995: One `.save-status` per page: a second section's message takes its own class (#233)
- 1002: Save nothing the page did not load (#233)
- 1012: Reaching a save handler past its disabled button in a spec (#233)
- 1034: A section of a shared settings map re-reads only its own keys (#233)
- 1043: Telling a refused POST from a failure: `api::post_json_status` (#221)
- 1054: A 204 answer has no body: call the `*_json_empty` helper (#229)
- 1063: A Nastavenia spec must wait for the LOADED settings before it clicks (#210)
- 1076: The Resolume segment: only a host that does not answer is a problem (#262)
- 1090: #266: the dashboard says in words what plays
  - 1101: No play / pause glyph as a STATE marker, anywhere.
  - 1104: **The list's word** is ONE pure rule, `sp_core::player_view:: playlist_status(state_known, state, transport, retry_on_program)` →…
  - 1121: A page load opens on the program.
  - 1129: **The paused label** (`state_label`): `(WaitingForScene, not Playing)` = "Pozastavené (mimo programu)" (it read "Čaká na scénu"; nothing…
  - 1132: **The preview slot** (`preview.md` "#266: the preview is offered only while the pipeline decodes"): `player_view::preview_slot` (transport…
  - 1138: **Mock:** a paused playlist off program = a `/__mock/tick` item `{state: "WaitingForScene", transport: "Paused", step_ms: 0}` (replayed to…
  - 1146: **Specs:** `e2e/playlist-status.spec.ts` (the words on the desktop rows and the mobile options, the red tally, no glyph, a live re-word in…
- 1153: Pointer, wheel and focus on a live SVG control (#278, the playlist EQ)
- 1187: The dashboard also runs in SongPlayer's own hidden app window (#256)
- 1202: The mock's preview stream never ends (#311)
- 1213: #248 the shared shell (mockup v2, `docs/mockups/songplayer-v2.html`)
  - 1215: ONE `<nav class="navbar">` for every width: a 72 px icon rail ≥ 901 px, a fixed bottom tab bar ≤ 900 px (Program, Naživo, Prezent., Blok…
  - 1221: The top bar's title is a `<span>` (`page-title`), never a heading: pages keep their own `<h1>`/`<h2>` and specs locate them by role + name…
  - 1224: The HealthBar is mounted ONCE: `compact` in the top bar, whole on `/stav` (the top bar's is not mounted there) — two mounts would duplicate…
  - 1231: A `fieldset`'s default `min-width` is its content's: one wide form row pushed the 390 px page sideways (`fieldset { min-width: 0 }`…
  - 1236: #379 the program bar (every page) and the ONE cut button
    - 1238: `App` mounts `ProgramControl` ONCE, as the FIRST child of `.app-main`, `position: sticky; top: 0`.
    - 1243: Amber border (`--warning`) + "⚠ Klik hneď prepína program" = a click there cuts at once, no question.
    - 1245: `components/program.rs` = the app's one program: `Program` (context: the one poll of `GET /api/v1/program`, `source`, `outputs`, `cut`…
    - 1251: `Program::read` drops a poll's answer asked for before a cut (`turn`), or the old source flashes back after a click.
    - 1255: The page always keeps the scrollbar's place (`scrollbar-gutter: stable`), or a long page would narrow the bar and move its buttons…
    - 1259: `CutButton` gives the focus back after a pointer click, takes no key repeat and never cuts by Space (#380: the Player's pause): the bar is…
    - 1262: `store.load_playlists()` is the ONE read of the playlists (app start, a page opened, an unlisted source on program, a presentation made or…
    - 1265: Its height is bounded: 2 rows of sources reserved, 3 at most, then they scroll (81 px at 1400 and 1280 with 17 sources, 140 px at ≤ 1150)…
    - 1270: The row scrolls to the source on program only on load and when a page is opened, never on a cut and never while a finger is on it…
    - 1273: A spec's touch swipe = CDP `Input.dispatchTouchEvent` (start, ten moves, end); `Input.synthesizeScrollGesture` scrolls nothing in the…
    - 1275: A post-deploy spec with raw `page.mouse` must centre its target first (`box-api.ts` `centreForDrag`): the sticky bar is at the top of EVERY…
  - 1279: #248 Prehľad (three columns)
  - 1296: #248 Naživo (set list | add panel)
  - 1308: #248 Texty (one filtered table)
  - 1323: #248 Dabing (the Naživo frame)
  - 1330: #248 Nastavenia (categories, save on change)

<!-- rules-split 75fe8f12 90d11b4c 90a1e182 9ce6bc9e 45f76339 bb0ec0ce 1ac8be81 4cbb3378 a562b11d e875391a 79ff8771 5033afac 9f99ec82 3274299c 6df52b58 4c96f36c 5228e133 bc278655 948cf306 9a2b96cd e4151733 228d0e68 8387c6cb 6d00e524 c13c1fe6 ef7b28ac 58716de9 5d3dbf52 7e189806 e5160586 6a64f997 92a354dc ead96e2e 8c38fe04 -->

## Newest sections, in full

## #248 the shared shell (mockup v2, `docs/mockups/songplayer-v2.html`)

### #379 the program bar (every page) and the ONE cut button

[… the earlier parts of this section are in the reference file]

- Amber border (`--warning`) + "⚠ Klik hneď prepína program" = a click there
  cuts at once, no question. Only cuts are inside it.
- `components/program.rs` = the app's one program: `Program` (context: the
  one poll of `GET /api/v1/program`, `source`, `outputs`, `cut`, `error`) and
  `CutButton`. A page never polls the program and never posts a cut itself.
  RED (`.cut-on`) = the button's source IS `Program::source`, nothing else:
  not the player's state, not a base colour. A page's own main cut takes the
  class `cut-main` (large, neutral). `.cut-on` changes no size.
- `Program::read` drops a poll's answer asked for before a cut (`turn`), or
  the old source flashes back after a click. Three failed reads in a row (an
  answer over 4 s is one) make the state `None`: "…", nothing red, every
  button still cuts.
- The page always keeps the scrollbar's place (`scrollbar-gutter: stable`),
  or a long page would narrow the bar and move its buttons; headless
  Chromium hides scrollbars, so a spec sees it only with
  `ignoreDefaultArgs: ["--hide-scrollbars"]`.
- `CutButton` gives the focus back after a pointer click, takes no key
  repeat and never cuts by Space (#380: the Player's pause): the bar is on
  every page.
- `store.load_playlists()` is the ONE read of the playlists (app start, a
  page opened, an unlisted source on program, a presentation made or
  deleted); only the newest ask's answer lands.
- Its height is bounded: 2 rows of sources reserved, 3 at most, then they
  scroll (81 px at 1400 and 1280 with 17 sources, 140 px at ≤ 1150); ≤ 900
  px on a touch screen (`pointer: coarse`, a spec needs `hasTouch` +
  `isMobile`) ONE 44 px row swiped sideways beside Blank (82 px). What else is sticky
  takes `top: calc(var(--program-bar-max) + …)`.
- The row scrolls to the source on program only on load and when a page is
  opened, never on a cut and never while a finger is on it
  (`show_on_program`, `touched`).
- A spec's touch swipe = CDP `Input.dispatchTouchEvent` (start, ten moves,
  end); `Input.synthesizeScrollGesture` scrolls nothing in the headless shell.
- A post-deploy spec with raw `page.mouse` must centre its target first
  (`box-api.ts` `centreForDrag`): the sticky bar is at the top of EVERY page,
  and a blind click there cuts the live program.

### #248 Prehľad (three columns)

- The grid is `.dashboard-body[data-testid="ov-grid"]`: picker | `ov-now`
  (the `PlaylistCard` with `show_songs=false`) | `ov-songs` (`VideoList`).
  `.playlist-workspace` is `display: contents`, so the workspace's two
  children ARE grid items — never give it its own box. ≤ 1250 px the songs
  go under the player (col 2), ≤ 900 px one column + the picker's `<select>`.
- The song search is `sp_core::shell::song_matches` (every query word in
  title or artist, case + Slovak diacritics folded by `shell::fold`); keep
  matching logic there, tested, never inline in the component.
- The picker groups rows Hudba / Prezentácie by `cut_groups` only with no
  `kinds` filter; the row is the `PickerRow` component (one renderer for
  every group). In the grid the `SP-…` scene label is hidden.
- `program-source` is the on-program NAME only (no "Na programe:" — the
  `● Na programe` title stands beside it); the page has no `<h1>`, specs
  wait on `page-title` "Program".

### #248 Naživo (set list | add panel)

- `/live` wraps the set list (`live-setlist-col`) and the "add songs" panel
  (`live-add-col`: `LiveCatalog` with its search `live-catalog-search`, then the
  `ImportBox`) in `.live-grid` (`live-grid`); the shared `Player` sits under it.
- Above 900 px the grid is `minmax(0,1fr) 380px`, the panel always open and its
  toggle `display:none`; at ≤ 900 px they stack and the panel folds behind
  `live-add-toggle`. A spec at the default 1280 viewport must NOT click the
  toggle (it is hidden) — assert it hidden; the phone case lives in
  `e2e/live-layout.spec.ts`.
- The catalog search is the Prehľad rule, `sp_core::shell::song_matches`.

### #248 Texty (one filtered table)

- `/lyrics` = `LyricsQueueCard`, three counts (`lyrics-stat-text` / `-star` /
  `-missing`), then ONE table `lyrics-table` of every playlist's songs (one
  `GET /api/v1/lyrics/songs?playlist_id=N` per playlist the store lists, asked
  once each), rows keyed `(playlist_id, video_id)` — the mock answers every
  playlist with the same 2 songs, so it shows 6 rows for its 3 playlists.
- Filters: `lyrics-search` (the Prehľad rule, `song_matches`), the state
  buttons `lyrics-filter-{all,star,base,missing}` and the select
  `lyrics-playlist-filter` ("Všetky playlisty" = 0). The counts follow the
  playlist filter only; `lyrics-reprocess-playlist` shows only with one
  playlist chosen. State, filter and counts are `sp_core::lyrics_view`.
- `LyricsPlaylistSection` and `.lyrics-playlist-section` are gone; Texty has
  no `PlaylistPicker` (its select is the playlist chooser).

### #248 Dabing (the Naživo frame)

- `/dabing` = `.live-grid.dabing-grid` (`dabing-grid`): `dabing-player-col`
  (the shared `Player`) | `dabing-add-col` (the shared `ImportBox`, then
  `DabingList`), 380 px above 900 px, stacked below. No `<h2>` — a spec waits
  on the top bar's `page-title` "Dabing". Layout: `e2e/dabing-layout.spec.ts`.

### #248 Nastavenia (categories, save on change)

- Categories `sp_core::shell::SETTINGS_CATEGORIES` in the left column
  (`settings-cats`, buttons `settings-cat-<key>`); ONE shown at a time — every
  block is wrapped in `SettingsCat key=…` and the others get `.settings-hidden`
  (still in the DOM: the form keeps and sends every field). `/settings#<key>`
  (and a `hashchange`) opens one; an unknown key opens `program`.
- A hidden field cannot be clicked/filled and role/label locators skip it:
  a spec opens the field's category first (`e2e/settings-save.ts`
  `openCategory`); `toHaveValue` on a hidden field still works.
  The same holds OUTSIDE `e2e/`: `ci.yml`'s inline "Verify dashboard via
  Playwright" spec clicks `settings-cat-connections` / `settings-cat-ai`
  before it looks for "OBS WebSocket" / "Google Gemini" (it failed E2E on
  ccc54bdd) — grep `.github/workflows` for any text a UI change hides.
- The main form has NO save button: its `change` (blur / Enter / checkbox /
  select) saves the whole form (`save`, same payload + "only when changed
  here" rules). Each committed change = one PATCH, so a spec that clicks a
  checkbox and types a port sees TWO PATCHes (the last carries both). Wait
  with `commitSettings` (blurs, waits `settings-save-status` `data-pending`
  0 + "Uložené"); a save with nothing changed = `submitSettings`
  (`requestSubmit`). "Zvukové výstupy" and the Resolume hosts keep their own
  explicit save (a half-typed output saved live would rebuild a running one).
- No `<h1>`/`data-testid` on the page root: the usage log's `<tag>` fallback
  spec (`ui-usage.spec.ts`) relies on the Resolume hosts' form having no
  testid ancestor.
