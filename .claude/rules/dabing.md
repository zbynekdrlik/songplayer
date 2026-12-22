---
paths:
  - crates/sp-server/src/db/models_dabing.rs
  - crates/sp-server/src/api/dabing.rs
  - crates/sp-server/src/api/dabing_probe.rs
  - e2e/post-deploy-dub-live.spec.ts
  - e2e/dub-live-gate*.ts
  - crates/sp-server/src/api/routes_import.rs
  - crates/sp-server/src/startup_dabing.rs
  - crates/sp-server/src/dabing/**
  - scripts/dub_worker.py
  - scripts/dub_live_session.py
  - scripts/dub_loudness.py
  - scripts/win_replace.py
  - scripts/tests/test_dub_worker*.py
  - scripts/tests/test_dub_live_session.py
  - scripts/tests/dub_live_fakes.py
  - sp-ui/src/pages/dabing.rs
  - sp-ui/src/components/dabing_list.rs
  - sp-ui/src/components/dub_toggle.rs
---

# Dabing (dubbing) feature — data model + section contract (#180 D1, epic #174)

The dubbing feature ("Dabing" — the word "sermon" appears NOWHERE in code/UI,
owner ruling #174) makes any video dubbable and adds an optimized **Dabing**
section for fast priority adds. Binding spec:
`docs/superpowers/specs/2026-09-17-dubbing-feature-design.md` (v2), shipped in
lanes D1–D6.

The full text of this rule is in `.claude/rules-reference/dabing.md`, which is not loaded automatically: before you change this area, grep that file for the topic, or take the line number from the index, and read that section there.

## Index of the full text (line number: section)

- 11: Data model (main decision: columns on `videos`, NOT a `dub_tracks` table)
- 23: Query surface — `db/models_dabing.rs` (declared `pub mod` in `db/mod.rs`)
- 43: Import must pass the cookie gate (#180 addendum)
- 57: API — `api/dabing.rs` (registered in `api/mod.rs`)
- 65: Seed — `startup_dabing.rs::ensure_dabing_playlist_exists`
- 73: UI
- 97: Cap discipline hit here (do not repeat the mistake)
- 105: Dabing D4 (#183) — SK dub synthesis via Gemini Live Translate (audio→audio)
  - 114: Chain + state machine
  - 127: Worker (`crates/sp-server/src/dabing/{mod,worker,child}.rs`)
    - 142: Round H step 2 (the FROZEN state, see the round-H section below):
  - 166: Child (`scripts/dub_worker.py live-translate` + `scripts/dub_live_session.py`)
  - 201: #184 round G — the dub mix is now the ONE global fader console (SUPERSEDES the per-video ratio below)
  - 237: Playback (`stems/reader.rs` + `stems/control.rs`)
  - 257: Cap note
  - 262: Known gotchas (D4, verified on win-resolume 18.9.2026)
- 287: Dabing D3 (#182) — EN/SK subtitles from the dub session (no second transcription)
  - 296: Transcript JSON schema (`scripts/dub_worker.py::build_transcripts`)
  - 322: Subtitle builder (`crates/sp-server/src/dabing/subtitles.rs`, pure + tested)
    - 324: Fragment `i` occupies the chunk-local output window `(t[i-1], t[i]]` (`t[-1]=0`).
    - 325: Fragments group into LINES (`group_fragments`): a line closes at a fragment whose text ENDS with sentence punctuation (`. ! ? …`…
    - 353: Line video time = `at_ms + local_ms / tempo` (legacy JSON without `at_ms`/ `tempo` → `start_ms` and `1.0`); `tempo` is clamped to…
    - 357: Two-pass timing (#182 release-review item 7 — no MIN-extension drift).
    - 367: A fragment group whose joined SK is empty after trim produces NO line (#182 item 9); an all-blank transcript yields an empty track, so…
    - 370: EN per line (round H3 #184 design 5806462894, paired by CONTENT-INTERVAL OVERLAP since round H5, design 5808420469) — timed by the INPUT…
    - 428: `words: None`, `source = "gemini-live-translate"` (`SOURCE_LIVE_TRANSLATE`).
  - 431: Persist through the SHARED writer (no parallel writer)
  - 443: Startup backfill for dubs finished before D3 (#182)
  - 455: Builder version + startup rebuild of stale tracks (#184 H5)
  - 480: Lyrics queue skips dub videos
  - 488: UI (chain + mixer)
- 508: Dabing round A+B (#184) — instant mix apply + one mixer rule on every page
- 548: Dabing rounds C / E / E2 (#184) — DELETED by round H step 2 (history only)
- 574: Dabing round H step 2 (#184) — the FROZEN dub path: ONE continuous Live session in the speaker's own voice
  - 582: The session (`scripts/dub_live_session.py::ContinuousSession`)
    - 583: ONE logical session: `translation_config{target_language_code: sk, echo_target_language: False}`, input + output transcription…
    - 588: **Pacing:** 100 ms frames at 1.0× on ONE wall-clock anchor (frame k at `anchor + k·0.1`, computed, never a summed sleep; the pacer's…
    - 594: GoAway = overlap, never a pause.
    - 616: Teardown never waits for a connect.
    - 627: **Drain:** `audio_stream_end` once after the last frame (one best-effort send on the active connection), then until 8 s without VOICED…
    - 631: Heartbeat on progress only:
    - 635: Python 3.11 teardown trap:
    - 642: Output chunks carry `arrival_s`, `conn`, `offset` (into the raw sink), `voiced`, `active` (arrived while its connection was the active one).
  - 645: Placement (`dub_worker.py`, pure + tested)
    - 646: `latency_ms = clamp_latency_ms(measure_latency_ms(first voiced output arrival, t0, input onset))`: first voiced output arrival − t0 (frame…
    - 651: EN latency (round H4, #184 design 5807466038):
    - 662: `place_output`: every chunk lands at `max(cursor, arrival − t0 − latency)` — ONE continuous stream per connection in arrival order (a burst…
    - 674: The WAV ends at the input's end or the last VOICED output, whichever is later (#257, `placed_length`).
    - 690: Transcriptions carry their arrival time and connection (`(arrival_s, text, conn)`, input AND output since round H3); EN, SK, `en_timed` and…
  - 702: Log lines the box acceptance reads (stderr → sp-server log)
  - 717: Tests
  - 740: The live gate (#232 unit 2, design 6807882928)
    - 749: The clip: the lowest `videos.id` with `normalized = 1`, its audio on disk, outside the test item and the songs that left their playlist…
    - 756: The dub, its transcripts, its `_dub_events.jsonl` and its work dir stay in that temp dir (dropped after).
    - 760: The answer `{ok, model, voice, youtube_id, start_ms, clip_ms, source, elapsed_ms, dub_ms, dub_rms_dbfs, sk_lines, sample, session, error}`…
    - 768: 409 (nothing sent) while paid AI is off, with no key, no venv python, no song or no ffmpeg; 200 with `ok: false` for an unreadable…
    - 773: `e2e/post-deploy-dub-live.spec.ts` (SNV only; PP's config lists its specs and leaves it out) gates through the pure `e2e/dub-live-gate.ts`…
    - 778: `cut_clip` / `measure_dub` / `ffmpeg_output` / `run_dub` / `read_back` and the route are `mutants::skip` glue; every decision is in a…
    - 780: UNVERIFIED until the first SNV run: the real session's time for a 20 s clip (expected ~20 s streaming + ≤ 8 s drain + the loudness passes…
  - 783: Upgrade path (the ONLY sanctioned change to this frozen path)
- 795: Dabing round F (#184) — the dub is loudness-matched to the audio it translates
  - 805: Rule: dub loudness = the MEASURED integrated loudness of the child's `--audio`, clamped to −24…−10 LUFS, applied with a two-pass LINEAR…
  - 828: Promote the dub with a POSIX rename, NEVER `os.replace` (#184 round F2).
    - 838: **The fix.** `scripts/win_replace.py::replace_file` opens the partial with `DELETE` access and calls…
    - 842: **What the reader sees.** The directory entry switches at once.
    - 845: **Off Windows** it is plain `os.replace`.
    - 846: **Buffer layout.** `build_rename_info` is pure and pinned on Linux (`scripts/tests/test_win_replace.py`): the x64 layout Flags@0…
    - 851: **Shipping.** `win_replace.py` is the 4th entry of `embedded_tool_scripts`, and `dub_worker.py` imports it at module load (`import…
    - 856: When the rename itself fails
    - 864: `parse_loudnorm_json` reads the last `{…}` block carrying `input_i` (CRLF-safe) and raises if the block is missing or incomplete.
    - 876: the 3-call orchestration with `_run_stderr` faked; no ffmpeg in eval-checks).
  - 878: Trim an old dub's drain silence (#257 review, a one-off)
    - 900: SNV, once after the deploy (MAIN SESSION OPS):
  - 925: Re-dub a video (e.g. the video 344 acceptance after deploy)
    - 928: `models_dabing::set_dub_requested(true)` sets `dub_status='queued'`, bumps `dub_requested_at` (the top of the newest-first queue) and sets…
    - 931: The dub worker (10 s tick) picks it up (`get_next_dub_job` selects `dub_status NOT IN ('none','ready')`), runs `mark_dub_synth` and ONE…
    - 935: `_assemble_dub` (round F), the transcripts JSON + subtitles store, then `mark_dub_ready`.
    - 938: Before it: deploy (the worker re-materialises the four embedded scripts via `ensure_script`), and CHECK `GET /api/v1/settings` — the…
    - 949: Pull the event log for offline timing analysis (never ssh, never `FileDownload` — it base64s into the transcript).

<!-- rules-split 6e38e101 f86a48cb 6813e85d 4104e9a4 ae54dd07 0338e80d eb90ab51 f80ec9b6 db624a67 919c0e36 866ebf73 c4b396ae d696f06d d851cb47 46e4a729 8f96d23c a44145e0 28715f44 919d957b 571c0878 b47c7b43 bc52029a 54aa109d 6ea49a9f 3e7649f3 ee7bd09b 3885a4b8 b6a49971 11ee0d17 0aed18fa -->

## Newest sections, in full

# Dabing round F (#184) — the dub is loudness-matched to the audio it translates

**Rule: dub loudness = the MEASURED integrated loudness of the child's `--audio`,
clamped to −24…−10 LUFS, applied with a two-pass LINEAR loudnorm (TP −1.5, LRA 11).**
`--audio` is what the session translates: since round H step 2 the VOCALS stem when
stems are done (`worker::dub_input_audio`), else the normalized ORIGINAL — so the
dub is matched to the voice it replaces in the 4-stream mix. For speech the two
measure the same (344: −14.5 / −14.5). The pure rules live in **`scripts/dub_loudness.py`**, which ships
next to the worker: it is the 3rd entry of `dabing::worker::embedded_tool_scripts`,
`dub_worker.py` imports it at module load, and it is in the CI ruff scope. If it is
missing on the box, every dub fails. `dub_worker.py::_assemble_dub` heartbeats
before each pass and makes three ffmpeg calls:

1. `loudness_measure_args(ff, audio)` does a loudnorm analysis of the input (null
   muxer), then `loudness_target(input_i)` applies the clamp (`-inf` clamps to −24,
   `NaN` raises).
2. `assembly_args(…, loudnorm_analysis_filter(target), None)` analyses the
   placed output (round H: the ONE `dub_placed.wav`, `stream_filter()`) to null.
3. `assembly_args(…, build_loudnorm_second_pass(mix, target), part, 48000)` writes
   `<base>_dub.part.flac` (`partial_out_path`) with `measured_I/LRA/TP/thresh` +
   `offset`, `linear=true`, `print_format=json`. It is promoted over the dub
   (`win_replace.replace_file`, see below) ONLY after ffmpeg exits 0 AND its
   loudness report parses. On any failure the partial is deleted and the PREVIOUS
   good dub stays. A partial left behind by a hard-killed child (stall timeout,
   server exit) is removed, with a log line, at the start of the next assembly.

**Promote the dub with a POSIX rename, NEVER `os.replace` (#184 round F2).** On Windows
`os.replace` is `MoveFileExW(MOVEFILE_REPLACE_EXISTING)`. It fails with `[WinError 5]
Access is denied` whenever ANY other handle has the target open, even one opened with
`FILE_SHARE_DELETE`. SongPlayer holds `<base>_dub.flac` open whenever the video is
loaded in SP-dabing, even paused: `stems/reader.rs` uses Rust std, which shares
READ|WRITE|DELETE. The reader's path comes from `stems::dub_path(audio)`, so it is fixed.
(A rename of the song moves the dub + transcripts with its whole file set, and the
dub worker re-links after `mark_dub_ready`, #136 `.claude/rules/song-files.md`.)
Box 2026-09-23: the rebuild of 344 failed at exactly that call, and would fail on
every retry while the video stayed loaded.
- **The fix.** `scripts/win_replace.py::replace_file` opens the partial with
  `DELETE` access and calls `SetFileInformationByHandle(FileRenameInfoEx,
  REPLACE_IF_EXISTS | POSIX_SEMANTICS)` (Windows 10 1709+). This is the same call
  Rust std's `fs::rename` falls back to.
- **What the reader sees.** The directory entry switches at once. The open reader
  keeps reading the OLD data through its handle, and the NEXT open (the next video
  load) gets the new dub. Playback never has to stop.
- **Off Windows** it is plain `os.replace`.
- **Buffer layout.** `build_rename_info` is pure and pinned on Linux
  (`scripts/tests/test_win_replace.py`): the x64 layout Flags@0, RootDirectory@8,
  FileNameLength@16 (UTF-16 BYTES, no NUL), FileName@20, sizeof 24. The struct uses
  explicit-width ctypes types, because `c_ulong` and `c_wchar` differ in size
  between Linux and Windows.
- **Shipping.** `win_replace.py` is the 4th entry of `embedded_tool_scripts`, and
  `dub_worker.py` imports it at module load (`import win_replace as wr`). It is in
  the CI ruff scope. Since #207 the stem worker ships it too (the stems are
  published the same way, `karaoke-stems.md`), and both workers write their
  scripts through the shared `embedded_scripts::materialise`.
- **When the rename itself fails** (a reader opened WITHOUT share-delete, a
  pre-1709 Windows, or a cache dir on a non-NTFS/network volume that lacks
  `FileRenameInfoEx`; there is deliberately no fallback to plain `FileRenameInfo`,
  because the box cache is on NTFS `C:`), the run fails loudly with the Win32 error
  and both paths.
  The old dub stays, and the dub row records the error and retries after the
  backoff.

`parse_loudnorm_json` reads the last `{…}` block carrying `input_i` (CRLF-safe) and
raises if the block is missing or incomplete. The stats (`source_i`, `target_i`,
`mix_i`, `output_i`, `normalization_type`) go to `<work_dir>/loudness.json` as
strict JSON (`json_safe_stats`: a non-finite value becomes `null`) and to the
`dub loudness: …` stderr line. That line is the last child log line, so it shows in
the sp-server "dub live-translate ok; stderr tail". ffmpeg silently falls back to
DYNAMIC mode when the linear gain would breach TP −1.5 or the mix LRA exceeds 11.
The child then logs a `dub loudness: WARNING … fell back to dynamic` line, and
`normalization_type` records which mode actually ran, so read it before trusting a
level. Local real-ffmpeg 6.1 smoke: source −14.75 → output −14.73 (linear), ebur128
orig −14.7 / dub −14.7. The mono stream → `-ac 2` upmix keeps the loudness (swr's
−3 dB centre gain). Tests: `scripts/tests/test_dub_worker_loudness.py` (pure helpers
+ the 3-call orchestration with `_run_stderr` faked; no ffmpeg in eval-checks).

## Trim an old dub's drain silence (#257 review, a one-off)

`dub_worker.py trim-tail --dub <dub.flac> --audio <original audio>` cuts a
dub made before #257 in place: at the ORIGINAL audio's length or its last
sample above −60 dBFS (any channel) + 50 ms, whichever is later
(`trim_frames`), never longer than the dub. It reads the dub in 65 536-frame
blocks (a 36-min dub never sits in memory); when it cuts anything it COPIES
the untouched dub to `<dub>.flac.prev` (a whole dub always stays under the
dub's name, SongPlayer may hold it open), writes the kept frames bit for bit
in the dub's own subtype to `<base>_dub.part.flac` and promotes it with
`win_replace` (the POSIX rename: a dub loaded in SP-dabing keeps playing the
old data until its next open). It never overwrites an existing `.prev`
(exit 1, a JSON error naming it) and never deletes a file. stdout: ONE JSON
line `{before_samples, after_samples, cut_ms}` (frames per channel; nothing
is written when nothing is cut). `.prev` is not in the song's file set
(`song-files.md`): a later title rename leaves it under the old name. #261's
daily cache sweep deletes it 14 days after the LATER of its own and its
dub's last write (the trim writes the cut dub), only while that dub is
there (`cache-sweep.md`); a `.prev` left under an old name goes with the
rest of its video once no row of it is left.
Tests: `scripts/tests/test_dub_worker_trim.py`.

**SNV, once after the deploy (MAIN SESSION OPS):** SNV has exactly ONE dub
(video 344, 35.9 min, ~7.8 s of drain silence). The tools-dir copy of
`dub_worker.py` is re-written only when a dub job runs (`ensure_script`),
so put the deployed commit's `scripts/dub_worker.py`, `dub_live_session.py`,
`dub_loudness.py` and `win_replace.py` into a fresh directory `$t` on the
box first (the four import each other at module load), then, in the
win-resolume MCP `Shell` (PowerShell):

```powershell
$dub = (Invoke-RestMethod http://127.0.0.1:8920/api/v1/dabing).videos |
  Where-Object video_id -eq 344 | Select-Object -ExpandProperty dub_file_path
$audio = $dub -replace '_dub\.flac$', '_audio.flac'
$py = 'C:\ProgramData\SongPlayer\cache\tools\lyrics_venv\Scripts\python.exe'
& $py (Join-Path $t 'dub_worker.py') trim-tail --dub $dub --audio $audio
```

`dub_file_path` is the dub's absolute path (`…_normalized_dub.flac`), the
original audio is the same base with `_audio.flac` (`stems::dub_path`).
Expect `before_samples` ≈ 103 650 768 (2159.4 s), `cut_ms` up to ~7 800
(less when the last word ran past the original), and the JSON's
`after_samples` / 48 000 ≥ the original's length. Then play 344 to its end
on program (a fresh open): the held last frame lasts at most to the last
word + 50 ms (or the original's end), and the song summary reads
`underruns_end=0`.

## Re-dub a video (e.g. the video 344 acceptance after deploy)

`PATCH /api/v1/videos/344/dub` with body `{"requested": true}` (204):
1. `models_dabing::set_dub_requested(true)` sets `dub_status='queued'`, bumps
   `dub_requested_at` (the top of the newest-first queue) and sets
   `stem_manual_priority=1` (harmless).
2. The dub worker (10 s tick) picks it up (`get_next_dub_job` selects
   `dub_status NOT IN ('none','ready')`), runs `mark_dub_synth` and ONE full
   continuous session over the whole video (a 36-min talk = ~36 min + drain;
   there is no partial reuse). The old `chunk_*` files are removed first.
3. `_assemble_dub` (round F), the transcripts JSON + subtitles store, then
   `mark_dub_ready`.

Before it: deploy (the worker re-materialises the four embedded scripts via
`ensure_script`), and CHECK `GET /api/v1/settings` — the Nastavenia form saves
`dub_voice` on every save, so a box that saved settings during round C still holds
`dub_voice=Charon` (a pinned voice). Set `{"dub_voice": "speaker"}` (or pick
`Hlas rečníka` in Nastavenia) for the frozen speaker-voice state. Verify in
`<cache>/<youtube_id>_dub/`: `session_summary.json` (connections, reconnects 0
failures, output/input 0.98–1.02, max voiced gap, latency, EN latency),
`loudness.json`; `<cache>/<base>_dub_events.jsonl` next to the dub; then an
ebur128 of the new `<base>_dub.flac` against the vocals stem on the same slice
(±1 LU, round F) and the stored EN/SK subtitle line count.

**Pull the event log for offline timing analysis (never ssh, never
`FileDownload` — it base64s into the transcript).** NEVER serve the cache dir
itself: it holds `cli-proxy-api-config.yaml` (may carry `claude-api-key`) and the
`.cli-proxy-api\` OAuth tokens (`ai/proxy.rs` works in `cache_dir`), and
`http.server` lists and serves dotfiles to the whole LAN. Copy the ONE file into
a fresh empty temp dir and serve only that, via the win-resolume MCP `Shell`
(PowerShell), detached, on the box's LAN address:

```powershell
$src = 'C:\ProgramData\SongPlayer\cache\<base>_dub_events.jsonl'
$d = New-Item -ItemType Directory (Join-Path $env:TEMP "sp-evlog-$(Get-Random)")
Copy-Item -LiteralPath $src (Join-Path $d 'events.jsonl')
$py = 'C:\ProgramData\SongPlayer\cache\tools\lyrics_venv\Scripts\python.exe'
$p = Start-Process -FilePath $py -WindowStyle Hidden -PassThru `
  -ArgumentList @('-m', 'http.server', '8931', '--bind', '10.77.9.201',
                  '--directory', "`"$d`"")
$p.Id; $d.FullName   # note both
```

From dev1: `curl -fo 344_dub_events.jsonl http://10.77.9.201:8931/events.jsonl`.
Then STOP that server and remove the copy on the box: `Stop-Process -Id <pid>;
Remove-Item -Recurse -LiteralPath '<temp dir>'` (only the pid you started). t0 in
the log = the `send_start` event's `t`; each `input_transcription` /
`output_transcription` event's `t` is its arrival on the same clock.
