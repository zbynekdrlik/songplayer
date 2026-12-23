---
paths:
  - "crates/sp-server/src/downloader/cache*.rs"
  - "crates/sp-server/src/downloader/mod.rs"
  - "crates/sp-server/src/peer/download*.rs"
  - "crates/sp-server/src/peer/follow_title*.rs"
  - "crates/sp-server/src/reprocess/**"
  - "crates/sp-server/src/startup.rs"
  - "crates/sp-server/src/song_relink*.rs"
  - "crates/sp-server/src/song_input*.rs"
  - "crates/sp-server/src/stems/mod.rs"
  - "crates/sp-server/src/stems/worker.rs"
  - "crates/sp-server/src/dabing/worker.rs"
  - "crates/sp-server/src/lyrics/idle_gate_abort.rs"
  - "crates/sp-server/src/lyrics/g35t_probe*.rs"
  - "crates/sp-server/src/db/models_stems*.rs"
  - "crates/sp-server/src/metadata/manual*.rs"
  - "crates/sp-server/src/playlist/retention*.rs"
  - "crates/sp-server/tests/startup_migration.rs"
  - "e2e/cache-layout*.ts"
  - "e2e/post-deploy-flac.spec.ts"
---

# A song's files are ONE set, named after its audio (#136)

On 29.9.2026 the metadata repair renamed ~99 songs' video + audio with two
independent renames. It left their stems under the old `_gf` name. Every
consumer derives the stem names from the CURRENT audio, so:

- the lyrics queue waited for stems forever (`WaitForStems`: `stem_status` was
  `done`, so the stem worker never re-ran them);
- the stem mixer played the plain mix;
- `stems_state` still read `ready` for all 344 songs.

Design record: #136 comment 5894034820.

## The two files of a cached song

- `{song}_{artist}_{video_id}_normalized[_gf]_video.mp4`: the YouTube video stream copied, never
  re-encoded. `_gf` marks a title that Gemini did not resolve.
- `{song}_{artist}_{video_id}_normalized[_gf]_audio.flac`: the YouTube Opus audio decoded, two-pass
  loudnorm to -14 LUFS, encoded to FLAC once. The signal stays lossless from here on.
- `MediaFoundationVideoReader` (Windows) reads the video and `SymphoniaAudioReader` (any platform) the
  audio; `SplitSyncedDecoder` keeps them together with the audio as the master clock, 40 ms tolerance.
- At start `startup::self_heal_cache` deletes old single-file `.mp4` songs and half pairs that no DB row
  records, and links complete pairs to their rows.

## The set

- A song = the video + the audio (the DB's `file_path` / `audio_file_path`)
  plus every file NAMED AFTER the audio: `downloader::cache::derived_files(audio)`
  = `[vocals, instrumental, dub, dub transcripts]` (`stems::stem_paths`,
  `stems::dub_path`, `stems::dub_transcripts_path`).
- These consumers derive those names from the CURRENT audio path:
  - the stem / dub mixer (`stems/reader.rs::open_audio_stream`);
  - the lyrics isolation (`idle_gate_abort::resolve_isolation_input`);
  - the live g35t probe (`lyrics/g35t_probe.rs::pick_clip`, #144), which
    reads the row and cuts its clip under `cache::SONG_FILES`;
  - `StemsState` (`models_stems::stems_on_disk`).
- The recorded `vocals_file_path` / `instrumental_file_path` / `dub_file_path`
  columns are a record kept in sync with every move. The dub worker's input
  choice (`dabing/worker.rs::dub_input_audio`) and the dashboard read them.
- A new file named after the audio goes into `derived_files`. The rename and
  the re-link then follow it.

## Rules

- **`move_as_unit` never loses a file it replaces.** A FILE already under a
  target name is set aside as `<name>.replaced`. It is deleted only once the
  whole unit has moved; a rollback gives it back. A directory at a target is
  never set aside, so the move fails on it.
  - A `to` that differs from `from` only in letter case is the SAME file on
    NTFS (`is_other_file` compares canonical paths), so it is never set aside.
    Setting it aside would lose the audio at the next start; review round 6
    found this before it shipped. When a path cannot be canonicalized, the
    unit rolls back rather than guess.
  - A `.replaced` is left over by a crash mid-unit, a failed give-back, a stuck
    move back, or a failed delete after the unit moved. It is never
    overwritten: the next set-aside of that name takes
    `<name>.2.replaced`, and so on. The startup self-heal WARNs each one:
    `self-heal: a replaced song file is still set aside …`. #261's daily
    cache sweep (`cache-sweep.md`) deletes one 30 days after its last
    write, and only while the name it was set aside from holds a file (it
    is then the stale copy the unit meant to delete); with that name empty
    it may be the only copy, and it stays.
  - Tests force a failing step with `move_as_unit_with(…, &Failing{…})`.
    `FileOps` is the seam; production uses `RealFs`. `Failing` fails a chosen
    stat, rename, identity check or delete, or marks every set-aside name taken
    (`cache_tests_files.rs`). A non-empty directory at the target also fails
    the move.
  - A stat the filesystem cannot answer is an error that rolls the unit back,
    never "absent". That holds for a source, a set-aside name, and the
    identity check. Set-aside names stop at `<name>.100.replaced`.
- **Rename a song only through `cache::rename_song_files(id, &old, &new)`**,
  never a hand-written `fs::rename` of one sidecar.
  - It moves derived → audio → video as ONE unit (`move_as_unit`).
  - A failed move (Windows refuses to rename a file another process holds open
    without share-delete) moves every file already moved back and returns the
    OLD set. The exception is a file whose move back ALSO failed
    (`MoveFailed::stuck`). A stuck audio is returned at its NEW name
    (`in_effect_after_failure`), so the row records where the file IS. The video
    moves last, so it is never stuck. A stuck stems pair or dub is re-linked at
    the next start; a lone stuck stem resets the row. A lone stuck
    `dub_transcripts.json`, where the dub moved back and its transcripts did
    not, is NOT re-linked, because the dub already sits under the audio's name.
    That dub plays, but it has no subtitles until it is dubbed again. It takes
    a double failure.
  - Record `SongFiles::columns()` of the set it RETURNS, on EVERY row that
    recorded the old set: the same video in another playlist is a second row
    pointing at the same files. The ONE statement for that is
    `SongColumns::record(pool, youtube_id, old_video, old_audio)`.
  - Four renamers today, all under `cache::SONG_FILES`: the metadata repair
    (`reprocess/mod.rs`); an operator's title correction
    (`metadata::manual::apply_to_video` = `spread_title` + `rename_rows`,
    ROZHODNUTÉ 5908227964: every row of the video, each row's set read
    right before its move and named after that row's title; a row with no
    files, `SongFiles::is_empty`, is skipped); a peer's title the exchange
    follows (#269, `peer::follow_title`: the same `rename_rows`, named after
    the peer's title, FIRST, and the title written by `spread_title` only
    when every set moved, so a held file is retried); and a finished
    download whose video was corrected while it ran
    (`metadata::manual::record_download`, review round 1: the fresh pair is
    renamed after the correction before it is recorded).
  - Read the old set from the DB right before the move, never from a batch
    snapshot (an earlier row may have moved it).
  - Hold `cache::SONG_FILES` (a process-wide async lock) from that read to the
    DB record. The re-link holds it from reading its rows to its last record,
    so a rename and a re-link never interleave on the same song. Tests prove it
    with two tasks: hold the lock, spawn the other side, show it waits.
- **A stem / dub job reads its input AFTER it holds the heavy slot
  (`song_input::job_input`, release 0.69.0 blockers).** A job is picked, then
  queues for the slot for minutes; a rename in between used to leave it on a
  path that no longer existed, and it took a penalised failure. Right after
  the slot, both workers re-read the row's audio (and, for the dub, the vocals
  stem + the stems status) under `cache::SONG_FILES`, then run on it
  (`SongInput::stem_job` / `dub_job`): the stem paths, the work dir and the
  re-link below follow the current audio.
  - No audio on disk after that read = a re-pick with NO penalty: no attempt,
    the status untouched, only `stem_next_attempt_at` / `dub_next_attempt_at`
    set `INPUT_MISSING_RECHECK` (10 min) ahead. Without that wait a song whose
    audio is gone for good would be picked again first on every tick, ahead of
    the rest of the queue (the stem queue is in-use-first, then by id; the dub
    queue newest request first).
  - Read under the lock, a missing file is a real loss, not the rename race.
    The WARN names the recorded path, and a dub also records it in
    `dub_error`: the Dabing tooltip (sp-ui `dabing_list.rs::chain_detail`)
    shows a non-empty `dub_error` after the chain path for a chain that is
    not failed too (e2e/dabing.spec.ts). The next re-read that finds the audio
    clears the note (`clear_missing_note`), and a (re-)request starts with
    `dub_error = NULL` (`set_dub_requested`).
    Nothing re-downloads a lost audio file (a row stays `normalized = 1`).
  - A rename can still land WHILE the job runs; the re-link below covers it.
  - Pinned by `song_input_tests.rs` (structural: slot → re-read → job →
    separation / synthesis in each `process_next`; the rename and the
    missing-audio cases on a real DB).
  - The node exchange (#229, `peer::stems`) calls `job_input` before it
    fetches a peer's stems: no audio here = the same no-penalty recheck and
    nothing transferred. A peer's stems land under the audio the row
    records AFTER the transfer (read under `SONG_FILES`), so they need no
    re-link.
- **A job that writes derived files re-links its song when it finishes.** The
  stem worker runs `song_relink::relink_song` after `mark_stems_done`
  (`record_stem_result`), and the dub worker after `mark_dub_ready`
  (`record_dub_ready`). A job writes under the name its song had
  when it STARTED, so a rename while it ran would strand the output.
  `relink_song(…, written_for)` takes that start-time audio. When the song was
  renamed, the rename already carried the song's OLDER files to the new name,
  so the job's own output is the fresh copy: it moves over them first, as one
  unit, and then the normal pass runs. Without that, a re-dub left its new dub
  stranded while the old one played (review round 4).
  - It moves EVERY file named after `written_for`. Those are the job's own
    files: a completed rename leaves nothing under the old name, and a stem
    job and a dub job never run at once (one heavy slot).
  - It is skipped when the current audio is missing.
  - If it fails (a target held open without share-delete), it rolls back and
    WARNs `re-link: a job's output could not follow the song's rename`. The
    output stays under the start name. When an older copy is under the current
    name, that copy stays in effect and NOTHING retries: re-queue the stems /
    dub. When there is none, the normal pass and the next start re-link the
    output like any drifted file.
- **Delete a superseded download through `remove_duplicates`.**
  - It removes the video, the audio and the stems (re-separated on their own).
  - It KEEPS the dub + transcripts. The re-link adopts them under the kept
    song's name (same YouTube id, same audio). A dub is operator-requested and
    nothing re-runs it.
- **A rollback after a failed rename undoes only what this attempt placed**
  (#229, `peer::download::adopt`). Rows of one video share files by name, so
  a final name can already hold another row's recorded file: read
  `try_exists` BEFORE the rename, and rename the file a player may hold open
  (the video: Media Foundation does not share delete; the audio reader
  does) FIRST, so its failure touches nothing. A test forces the failure
  with a DIRECTORY at the target name: renaming a file onto an existing
  directory fails on Linux (EISDIR) and on Windows.
- **The local download's failed video rename keeps an audio a row records**
  (#229 follow-up lane, `downloader/mod.rs::place_video`). The download
  normalizes straight into `audio_final`, the name every row of the video
  records; when the video then cannot take its name (another row's video
  held open on Windows), the attempt drops its video temp (its audio temp
  went right after the normalize), and drops the audio only when no row
  records it (`cache::recorded_by_a_row`, the self-heal's own ownership
  query over the five recording columns, #261 `RECORDING_COLUMNS`, read
  and deleted under `cache::SONG_FILES`; a failed read keeps
  it, WARNed). Pinned by
  `mod_tests.rs::a_failed_video_rename_keeps_the_audio_two_rows_record`
  (RED → GREEN), `…_drops_an_audio_no_row_records` (no orphan) and
  `…_keeps_the_audio_when_the_rows_cannot_be_read`.
  - Known, not fixed here: the normalize itself (`normalize_audio` pass 2)
    writes straight into that shared name, so an ffmpeg that dies half-way
    leaves a truncated audio other rows play. Normalizing into a temp name
    and renaming needs a rename onto a file a player holds open on Windows
    (the POSIX rename `win_replace` gives the Python children; nothing in
    Rust does it yet): a follow-up candidate, #229 follow-up lane review.
- **The #260 retention deletes a song's whole set, never a file another
  row records** (`playlist::retention`, `playlist-membership.md`): a row
  marked 365 days ago goes with its video, audio and `derived_files`,
  except every file another row records in any path column
  (`models_membership::recorded_elsewhere`) and every file named after an
  audio another row records; video first, under `cache::SONG_FILES`, a
  failed delete keeps the row for the next pass.
- **`startup::self_heal_cache` never deletes an orphan half-sidecar a row
  records.** That half belongs to a song split across two names (a move-back
  that failed); it is kept and WARNed. The post-deploy FLAC check accepts
  exactly that shape (`e2e/cache-layout.ts`, unit-tested by
  `e2e/cache-layout.spec.ts`): one youtube id with no complete pair, one lone
  video half and one lone audio half. The videos API has no file paths, so it
  reads the shape from disk; any other lone half still fails it.
- **Re-link (`song_relink`: `relink_derived_files` at startup, `relink_song`
  after a job)** runs after the pair re-link and the duplicate removal. It
  skips a row whose audio is missing.
  - `done` stems missing under the audio's name come from the old name with the
    NEWEST stems pair holding BOTH stems, never a pair mixed from two names;
    else the row is reset to pending (`models_stems::requeue_lost_stems` = the
    `enqueue_stems` reset + the recorded paths cleared).
  - A `ready` dub comes from the old name with the newest dub, with its
    transcripts. A dub no name holds is WARNed + counted, never reset.
  - Each unit is ranked by its OWN files' age; `derived_file_owners` only lists
    names, in path order.
  - A failed move leaves the row for the next pass. The columns are written
    only when they differ. The cache is scanned (`derived_file_owners`) at
    most once per pass, and only when a unit is missing.
  - Its WARNs start with `re-link:`, because it runs after jobs too. The
    startup pass's INFO count line starts with `self-heal:`.
  - Leftovers are never deleted by inference: an old stems pair not chosen,
    or a superseded dub the kept row did not adopt, stays on disk. It costs
    disk space, never correctness, and deleting by name could destroy the only
    copy of an operator-requested dub. #261's cache sweep keeps this: it
    deletes a song's files only once NO row of its video is left.

## Box verification (after a deploy that runs the self-heal)

- Startup log, one INFO line: `self-heal: re-linked the stems / dub left under
  an old name stems_relinked=N stems_reset=N dubs_relinked=N dubs_missing=N`.
- Each file moved is logged as `cache: moved a song file from=… to=…`. A file
  replaced by a move is logged `cache: setting aside the older file under a song
  file's new name` (INFO). That is normal after a job that finished after a
  rename.
- A `self-heal: a replaced song file is still set aside … <path>` WARN
  repeats at every start until someone acts. Compare that `.replaced` file
  with the file now under the name it was set aside from. Delete it by hand
  if it is an older copy (the cache sweep deletes it 30 days after its last
  write anyway); restore it if the name is empty (the sweep never deletes
  that one).
- Tripwire WARN: `lyrics: stems are recorded done but the vocals file is
  missing under the audio's name`. The rename and the post-job re-link keep
  it quiet. One known cause remains outside the rename path:
  - the 48 kHz self-heal (`flip_wrong_sample_rate_rows`) sets
    `normalized = 0`;
  - the download worker then asks the metadata providers again and can save
    the audio under a NEW name;
  - the `done` stems stay under the old one, and the lyrics wait until the
    next start.

  The next start's self-heal repairs it: the old pair is removed as a
  duplicate, the stems are reset to pending, and the dub is adopted. Any other
  firing means an unknown drift; grep that song's id in the re-link lines.

## Tests

- A stems-`ready` fixture must write the REAL stem files where
  `stem_paths(audio_file_path)` derives them
  (`db::models_stems::fixtures::give_real_stems`). A `done` row with made-up
  recorded paths IS this bug.
- A rename that fails on both Linux and Windows: a NON-EMPTY directory at the
  target path.
- A REAL stat error (not NotFound) is a path "inside" a regular file
  (`file/x` → ENOTDIR). It works on Unix only; on Windows that path reads as
  NotFound, so such a test is `#[cfg(unix)]`
  (`a_real_stat_error_is_never_read_as_absent`).
- A regex-matched sidecar name needs TWO name components before the id
  (`{song}_{artist}_{id}_normalized…`). A test file named `Debris_{id}_…` is
  not a sidecar at all, so the scan ignores it.
- `downloader/` is excluded from the mutation gate (substring
  `sp-server/src/downloader/`). `cache.rs` logic is still unit-tested
  (`cache_tests_files.rs`), while the DB-driving pass lives in the gated
  `song_relink.rs`.
