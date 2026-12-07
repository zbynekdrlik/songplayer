//! Database layer — SQLite pool creation and manual migration system.

pub mod models;
pub mod models_blocked; // #265 the node's song block list (V44)
pub mod models_dabing; // #180 dubbing D1 queries (own module, 1000-line cap)
pub mod models_membership; // #260 a row's membership in its YouTube playlist (V40)
pub mod models_peer; // #229 the node exchange's tables (own module, models.rs is at the cap)
pub mod models_playlist_fx; // #242 a playlist's own volume + EQ (V33 columns)
pub mod models_playlist_fx_profiles; // #355 another node's copy of each playlist's sound (V46)
pub mod models_playlists; // #225 every playlist id, for the WS on-connect replay (own module, 1000-line cap)
pub mod models_register; // #250 a lyrics track's register check (V36 columns)
pub mod models_set_list; // #261 a set list stays numbered 0..N-1 (removal, a playlist's DELETE)
pub mod models_stems; // #14 karaoke stem-separation queries (own module, 1000-line cap)
pub mod models_stems_priority; // #195 tiered in-use-first stems selector (own module, 1000-line cap)
pub mod models_ui_usage; // #256 the dashboard's usage log (V42)
pub mod startup_open; // #229 the startup open waits out a briefly locked database

use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::{Row, SqlitePool};
use std::str::FromStr;
use std::time::Duration;

/// The row filter of every worker queue — download, stems, lyrics, dub,
/// metadata repair, video upgrade — and of the dashboard counts of those
/// queues: never the #228 test item (`test_item::not_test_item!`), never a
/// row whose song left its YouTube playlist (#260, V40 `removed_at`). An
/// unqualified fragment like the test item's: both columns are only on
/// `videos`. A macro so a queue's `concat!` takes it.
macro_rules! queue_row {
    () => {
        concat!(
            crate::test_item::not_test_item!(),
            " AND ",
            crate::presentation::not_presentation_item!(), // #362
            " AND removed_at IS NULL"
        )
    };
}
pub(crate) use queue_row;

/// #261: a row of an ACTIVE playlist (an unqualified fragment like
/// [`queue_row!`]). The stems queue (pick, tiers, position, count) and the
/// video upgrade's counts splice it, as the download and lyrics queues
/// already ask `p.is_active = 1`: a deactivated playlist's songs are not
/// processed while they wait for #260's retention.
macro_rules! active_playlist {
    () => {
        "playlist_id IN (SELECT id FROM playlists WHERE is_active = 1)"
    };
}
pub(crate) use active_playlist;

/// #265: a row the selection may PICK on its own — the youtube selector's
/// queries (the pick and its rotation restart) and Loop's remembered song
/// after a restart: still in its YouTube playlist (#260, V40 `removed_at`)
/// and its song not blocked on this node (V44 `blocked_songs`, by YouTube
/// id, so every playlist's row of it). The ONE "never pick" predicate;
/// qualified with `v.` (`videos v`). An operator's play-video by id and a
/// custom set list do not ask it: a block stops automatic picks only.
macro_rules! pickable_row {
    () => {
        "v.removed_at IS NULL AND NOT EXISTS \
         (SELECT 1 FROM blocked_songs b WHERE b.youtube_id = v.youtube_id)"
    };
}
pub(crate) use pickable_row;

/// All migrations as (version, SQL) tuples.
/// Each SQL string may contain multiple statements separated by semicolons.
const MIGRATIONS: &[(i32, &str)] = &[
    (1, MIGRATION_V1),
    (2, MIGRATION_V2),
    (3, MIGRATION_V3),
    (4, MIGRATION_V4),
    (5, MIGRATION_V5),
    (6, MIGRATION_V6),
    (7, MIGRATION_V7),
    (8, MIGRATION_V8),
    (9, MIGRATION_V9),
    (10, MIGRATION_V10),
    (11, MIGRATION_V11),
    (12, MIGRATION_V12),
    (13, MIGRATION_V13),
    (14, MIGRATION_V14),
    (15, MIGRATION_V15),
    (16, MIGRATION_V16),
    (17, MIGRATION_V17),
    (18, MIGRATION_V18),
    (19, MIGRATION_V19),
    (20, MIGRATION_V20),
    (21, MIGRATION_V21),
    (22, MIGRATION_V22),
    (23, MIGRATION_V23),
    (24, MIGRATION_V24),
    (25, MIGRATION_V25),
    (26, MIGRATION_V26),
    (27, MIGRATION_V27),
    (28, MIGRATION_V28),
    (29, MIGRATION_V29),
    (30, MIGRATION_V30),
    (31, MIGRATION_V31),
    (32, MIGRATION_V32),
    (33, MIGRATION_V33),
    (34, MIGRATION_V34),
    (35, MIGRATION_V35),
    (36, MIGRATION_V36),
    (37, MIGRATION_V37),
    (38, MIGRATION_V38),
    (39, MIGRATION_V39),
    (40, MIGRATION_V40),
    (41, MIGRATION_V41),
    (42, MIGRATION_V42),
    (43, MIGRATION_V43),
    (44, MIGRATION_V44),
    (45, MIGRATION_V45),
    (46, MIGRATION_V46),
    (47, migration_v47::MIGRATION_V47),
];

const MIGRATION_V1: &str = "
CREATE TABLE playlists (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    youtube_url TEXT NOT NULL,
    ndi_output_name TEXT NOT NULL DEFAULT '',
    obs_text_source TEXT,
    playback_mode TEXT NOT NULL DEFAULT 'continuous',
    is_active INTEGER NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE videos (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    playlist_id INTEGER NOT NULL REFERENCES playlists(id) ON DELETE CASCADE,
    youtube_id TEXT NOT NULL,
    title TEXT,
    song TEXT,
    artist TEXT,
    metadata_source TEXT,
    gemini_failed INTEGER NOT NULL DEFAULT 0,
    duration_ms INTEGER,
    file_path TEXT,
    normalized INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE UNIQUE INDEX idx_videos_playlist_youtube ON videos(playlist_id, youtube_id);

CREATE TABLE play_history (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    playlist_id INTEGER NOT NULL REFERENCES playlists(id) ON DELETE CASCADE,
    video_id INTEGER NOT NULL REFERENCES videos(id) ON DELETE CASCADE,
    played_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE INDEX idx_play_history_playlist ON play_history(playlist_id, played_at);

CREATE TABLE settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE resolume_hosts (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    label TEXT NOT NULL,
    host TEXT NOT NULL,
    port INTEGER NOT NULL DEFAULT 8090,
    is_enabled INTEGER NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE resolume_clip_mappings (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    host_id INTEGER NOT NULL REFERENCES resolume_hosts(id) ON DELETE CASCADE,
    playlist_id INTEGER NOT NULL REFERENCES playlists(id) ON DELETE CASCADE,
    clip_token TEXT NOT NULL
);

CREATE UNIQUE INDEX idx_clip_mappings_unique ON resolume_clip_mappings(host_id, playlist_id, clip_token);
";

const MIGRATION_V2: &str = "
ALTER TABLE playlists ADD COLUMN resolume_title_token TEXT NOT NULL DEFAULT '';
";

const MIGRATION_V3: &str = "
ALTER TABLE playlists DROP COLUMN obs_text_source;
ALTER TABLE playlists DROP COLUMN resolume_title_token;
";

const MIGRATION_V4: &str = "
ALTER TABLE videos ADD COLUMN audio_file_path TEXT;
UPDATE videos SET normalized = 0;
";

const MIGRATION_V5: &str = "
ALTER TABLE videos ADD COLUMN has_lyrics INTEGER NOT NULL DEFAULT 0;
ALTER TABLE videos ADD COLUMN lyrics_source TEXT;
ALTER TABLE playlists ADD COLUMN karaoke_enabled INTEGER NOT NULL DEFAULT 1;
";

// V6 resets all lyrics after disabling YouTube auto-subs source.
// Forces reprocessing with LRCLIB-only (clean lyrics).
const MIGRATION_V6: &str = "
UPDATE videos SET has_lyrics = 0, lyrics_source = NULL;
";

// V7 = re-run of V6's lyrics reset.
//
// V6 ran on machines before the startup.rs stale-file cleanup landed.
// On those machines, normalized rows were re-linked to stale lyrics files
// that still existed on disk, short-circuiting the reprocessing intent.
// V7 forces another reset now that startup actually deletes those files.
const MIGRATION_V7: &str = "
UPDATE videos SET has_lyrics = 0, lyrics_source = NULL;
";

// V8 (historical) downgraded rows whose lyrics_source combined lrclib with
// whole-song Qwen3 output back to plain 'lrclib' so the retroactive-alignment
// loop (since removed) could re-run them through the vocal-isolation path.
// V9 supersedes V8 by resetting every row unconditionally.
const MIGRATION_V8: &str = "
UPDATE videos SET lyrics_source = 'lrclib' WHERE lyrics_source LIKE 'lrclib+qwen3%';
";

// V9 = reset all lyrics rows to re-process them through the new
// YT-subs-first pipeline. Retires 'lrclib+qwen3' (whole-song alignment)
// in favour of 'yt_subs+qwen3' (chunked) or plain 'lrclib' (line-level
// fallback). Idempotent: a row already at (0, NULL) is a no-op.
const MIGRATION_V9: &str = "
UPDATE videos SET has_lyrics = 0, lyrics_source = NULL;
";

// V10 = re-reset rows that fell into the partial 'yt_subs' state during
// the first deploy of v0.16.x — bootstrap failed there, so the YT-subs
// fetch succeeded but chunked alignment never ran and the rows persisted
// as (has_lyrics=1, lyrics_source='yt_subs'). The worker uses
// `get_next_video_for_lyrics` (3-bucket priority queue) which filters on
// has_lyrics=0, so without V10 those rows would never be re-picked-up.
// Reset them so the now-fixed alignment pipeline gets a second shot.
// Scoped to 'yt_subs' rows only — LRCLIB-line-level rows are correct
// as-is and shouldn't pay another reprocessing cycle.
const MIGRATION_V10: &str = "
UPDATE videos SET has_lyrics = 0, lyrics_source = NULL WHERE lyrics_source = 'yt_subs';
";

// V11 = reset 'yt_subs+qwen3' rows so they re-run through the long-line-
// splitting chunking introduced to fix #119 Housefires (32-word SRT
// events collapsed 27 words onto the same start_ms). Scoped to that
// source only — LRCLIB-line-level rows are unaffected and don't pay
// another reprocessing cycle.
const MIGRATION_V11: &str = "
UPDATE videos SET has_lyrics = 0, lyrics_source = NULL WHERE lyrics_source = 'yt_subs+qwen3';
";

// V12 adds pipeline version tracking + quality score + manual reprocess priority.
// Defaults: pipeline_version=0 (routes every existing row into the stale bucket
// when LYRICS_PIPELINE_VERSION >= 1), quality_score=NULL (NULLS FIRST treats
// them as worst), manual_priority=0 (not user-triggered).
const MIGRATION_V12: &str = "
ALTER TABLE videos ADD COLUMN lyrics_pipeline_version INTEGER NOT NULL DEFAULT 0;
ALTER TABLE videos ADD COLUMN lyrics_quality_score REAL;
ALTER TABLE videos ADD COLUMN lyrics_manual_priority INTEGER NOT NULL DEFAULT 0;
";

// V13 introduces the "custom" playlist kind for the Live/DJ-style set list.
//
// - `kind` text defaults to 'youtube' so every existing playlist keeps its
//   behavior. `current_position` is only meaningful for kind='custom' and
//   tracks which item in the set list was last played (so Skip advances).
// - `playlist_items` stores ordered references to existing videos. Videos
//   themselves still live under their *home* youtube playlist; this table
//   just names positions.
// - The 'ytlive' seed row is intentionally NOT inserted here. Seeding it
//   in the migration caused pre-existing tests (which call run_migrations on
//   an empty pool and count rows or hard-code playlist_id=1) to regress.
//   The row is created by `startup::ensure_live_playlist_exists` instead,
//   which runs whenever the server actually starts.
const MIGRATION_V13: &str = "
ALTER TABLE playlists ADD COLUMN kind TEXT NOT NULL DEFAULT 'youtube';
ALTER TABLE playlists ADD COLUMN current_position INTEGER NOT NULL DEFAULT 0;

CREATE TABLE playlist_items (
    playlist_id INTEGER NOT NULL,
    video_id INTEGER NOT NULL,
    position INTEGER NOT NULL,
    added_at INTEGER NOT NULL DEFAULT (strftime('%s','now')),
    PRIMARY KEY (playlist_id, position),
    FOREIGN KEY (playlist_id) REFERENCES playlists(id) ON DELETE CASCADE,
    FOREIGN KEY (video_id) REFERENCES videos(id) ON DELETE CASCADE
);
CREATE UNIQUE INDEX idx_playlist_items_playlist_video
    ON playlist_items (playlist_id, video_id);
";

// V14 adds per-song suppress_resolume_en flag. Songs whose YouTube video
// has lyrics baked in (visual subtitles inside the video frame) set this
// to 1 to tell Resolume to skip the #sp-subs EN push — otherwise the same
// line shows twice on the wall. SK subs + Presenter current_text remain
// unaffected.
const MIGRATION_V14: &str = "
ALTER TABLE videos ADD COLUMN suppress_resolume_en INTEGER NOT NULL DEFAULT 0;
";

// V15 — operator-provided lyrics override. For songs where YouTube has
// no manual subs, no lyrics in description, and no LRCLIB match, the
// Gemini alignment path has no reference text and the song ships as
// `source=no_source`. Giving operators a field to paste lyrics text
// unblocks Gemini alignment for those songs without cache-file hacks.
// The worker's `gather_sources` picks this up as the highest-priority
// candidate when non-empty.
const MIGRATION_V15: &str = "
ALTER TABLE videos ADD COLUMN lyrics_override_text TEXT;
";

// V16 — per-song lyrics time-axis shift. Applied at render time so the
// operator can correct systematic lead/lag on a single song without
// reprocessing (e.g. Gemini's uniform-duration hallucinations observed
// during the 2026-04-23 event). Signed: positive = delay display
// (effectively shorter lead), negative = advance display (longer lead).
// Defaults to 0 for existing rows so untouched songs behave identically.
const MIGRATION_V16: &str = "
ALTER TABLE videos ADD COLUMN lyrics_time_offset_ms INTEGER NOT NULL DEFAULT 0;
";

// V17 — Spotify track ID for Tier-1 SpotifyLyricsFetcher. Manually
// assigned per video for line-synced lyrics via public proxy. NULL when
// not set; fetcher silently skips when None.
// Note: migration runner enforces idempotency via schema_version;
// this raw ALTER would error if applied twice manually.
const MIGRATION_V17: &str = "
ALTER TABLE videos ADD COLUMN spotify_track_id TEXT;
";

const MIGRATION_V18: &str = "
ALTER TABLE videos ADD COLUMN spotify_resolved_at TEXT;
UPDATE videos SET spotify_resolved_at = datetime('now') WHERE spotify_track_id IS NOT NULL;
";

// V19: Add lyrics_processed_at + lyrics_alignment_model columns for audit
// and reprocess-decision SQL queries. Both NULLABLE. Existing rows stay
// NULL — honest signal that we do not know when/how they were processed.
const MIGRATION_V19: &str = "
ALTER TABLE videos ADD COLUMN lyrics_processed_at TEXT;
ALTER TABLE videos ADD COLUMN lyrics_alignment_model TEXT;
";

// V20 (#140) — per-row download retry bookkeeping. A video that fails
// download/normalize used to sit at the front of `fetch_next_unprocessed`'s
// `ORDER BY v.id` forever, blocking every video behind it in the queue.
// `download_attempts` counts consecutive failures, `last_download_error`
// carries the tail of the last error for operator visibility, and
// `next_attempt_at` (RFC3339 UTC, NULL = eligible now) lets the selection
// query skip a row until its exponential backoff elapses. All three reset
// to (0, NULL, NULL) the moment a row succeeds.
const MIGRATION_V20: &str = "
ALTER TABLE videos ADD COLUMN download_attempts INTEGER NOT NULL DEFAULT 0;
ALTER TABLE videos ADD COLUMN last_download_error TEXT;
ALTER TABLE videos ADD COLUMN next_attempt_at TEXT;
";

// V21 (#142) — ★ reference marker + owner feedback loop. `lyrics_reference`
// flags a song as carrying Claude's verified "reference" lyrics (the LED
// wall showed " ★" on its lines until #241 removed it from the wall: Arena's
// SK font had no U+2605; the dashboard keeps the ★). When the owner flags a
// starred song as wrong from the dashboard ("Nesedí"), the feedback
// endpoint clears the flag, stamps `lyrics_reference_rejected_at`, and
// stores the owner's note in `lyrics_reference_note`. Existing rows default
// to (0, NULL, NULL) — not a reference, no rejection on file.
const MIGRATION_V21: &str = "
ALTER TABLE videos ADD COLUMN lyrics_reference INTEGER NOT NULL DEFAULT 0;
ALTER TABLE videos ADD COLUMN lyrics_reference_rejected_at TEXT;
ALTER TABLE videos ADD COLUMN lyrics_reference_note TEXT;
";

// V22 (#144) — per-row lyrics retry backoff, mirroring the download retry
// bookkeeping added in V20 (#140). A song the lyrics worker cannot process
// this pass (missing AAI key, vocal isolation failed, transient ASR error)
// used to leave the row unstamped, so `get_next_video_for_lyrics` re-selected
// it every 5 s tick (37-min hot-loop observed on 3_ccqgwVZYM, 2026-09-12).
// `lyrics_attempts` counts consecutive deferrals; `lyrics_next_attempt_at`
// (strftime '%Y-%m-%dT%H:%M:%fZ' UTC, NULL = eligible now) lets every bucket
// query skip a row until its exponential backoff elapses. Both reset to
// (0, NULL) the moment a row succeeds or reaches a terminal stamp.
const MIGRATION_V22: &str = "
ALTER TABLE videos ADD COLUMN lyrics_attempts INTEGER NOT NULL DEFAULT 0;
ALTER TABLE videos ADD COLUMN lyrics_next_attempt_at TEXT;
";

// V23 (#152) — per-song SK translation gender override + translation version.
// `lyrics_translation_gender` (NULL = auto/default, 'm' = masculine, 'f' =
// feminine) selects which grandparent framing the translator prompt uses so
// first-person Slovak forms carry the right grammatical gender (owner report
// 2026-09-13: a male-sung song came out female). `lyrics_translation_version`
// (default 0) tracks which LYRICS_TRANSLATION_VERSION the persisted SK lines
// were produced under; a stale row (< current) is re-translated (translation
// only, no re-alignment, no lyrics_pipeline_version change). Existing rows
// default to (NULL, 0) so every song re-translates once under the new prompt.
const MIGRATION_V23: &str = "
ALTER TABLE videos ADD COLUMN lyrics_translation_gender TEXT;
ALTER TABLE videos ADD COLUMN lyrics_translation_version INTEGER NOT NULL DEFAULT 0;
";

// V24 (#14) — karaoke stem separation bookkeeping. Additive, no data loss.
// The stem worker separates each normalized `{id}_audio.flac` into a vocals +
// instrumental sidecar (48 kHz stereo, no dereverb) under the #154 idle gate,
// then records the two paths + a status here. `stem_status` NULL = pending
// (never attempted); 'done' = both sidecars written; 'failed' = separation
// errored (retried with backoff); 'unsupported' = terminal (e.g. audio too
// long). `stem_attempts` + `stem_next_attempt_at` mirror the V22 lyrics retry
// backoff so a broken row does not hot-loop the worker. Existing rows default
// to (NULL, NULL, NULL, 0, NULL) → every cached song is queued for separation.
const MIGRATION_V24: &str = "
ALTER TABLE videos ADD COLUMN vocals_file_path TEXT;
ALTER TABLE videos ADD COLUMN instrumental_file_path TEXT;
ALTER TABLE videos ADD COLUMN stem_status TEXT;
ALTER TABLE videos ADD COLUMN stem_attempts INTEGER NOT NULL DEFAULT 0;
ALTER TABLE videos ADD COLUMN stem_next_attempt_at TEXT;
";

// #162: replace the idle-ONLY lyrics gate with a priority regime. The single
// operator switch is now `lyrics_processing_mode` (default `low-priority`); the
// removed boolean `lyrics_gate_when_playing` is dropped here. Migration of its
// old values folds to the low-priority default: an old `false` row was the
// pre-#162 mitigation, and an old `true` row was the idle-only gate the owner
// never approved as the default — BOTH become `low-priority` (i.e. no
// `lyrics_processing_mode` row → the code default). So this migration only
// deletes the stale key. (#286 deleted the idle-only mode itself: nothing
// reads `lyrics_processing_mode` any more, a stored row is ignored.)
const MIGRATION_V25: &str = "
DELETE FROM settings WHERE key = 'lyrics_gate_when_playing';
";

// V26 (#180 — dubbing D1) — per-video dub bookkeeping, additive, no data loss.
// The dubbing chain (stems → EN transcript → SK translation → SK synth) records
// its position + artefacts here, mirroring the V24 stems / V22 lyrics-backoff
// column pattern. `dub_status` values:
//   none      = not requested (default)
//   queued    = requested, waiting for the chain
//   stems     = voice/ambient separation in progress/done
//   transcript= EN transcript in progress/done
//   translation = SK translation in progress/done
//   synth     = SK dub synthesis in progress
//   ready     = dub.flac written, playable through the mixer
//   failed    = a step errored (retryable); `dub_error` carries the tail
// `dub_mix_ratio` (0.0..=1.0, default 1.0) is the original-voice↔dub blend the
// mixer applies. `stem_manual_priority` gives the stems worker a manual bucket
// (D3 uses it) so a dub-requested video's stems run ahead of the oldest-first
// queue. Existing rows default to (0, 'none', …, 1.0, …, 0) → no dub requested.
// #184 round C: `dub_voice_ref_path` is REPURPOSED as the pinned dub voice NAME
// (e.g. 'Charon') — it was dead plumbing from the abandoned clone lane (no voice
// reference selection, owner ruling #174), so no schema change; it now stores the
// resolved Gemini Live Translate voice per video (see `models_dabing::set_dub_voice`).
const MIGRATION_V26: &str = "
ALTER TABLE videos ADD COLUMN dub_requested INTEGER NOT NULL DEFAULT 0;
ALTER TABLE videos ADD COLUMN dub_status TEXT NOT NULL DEFAULT 'none';
ALTER TABLE videos ADD COLUMN dub_file_path TEXT;
ALTER TABLE videos ADD COLUMN dub_engine TEXT;
ALTER TABLE videos ADD COLUMN dub_voice_ref_path TEXT;
ALTER TABLE videos ADD COLUMN dub_mix_ratio REAL NOT NULL DEFAULT 1.0;
ALTER TABLE videos ADD COLUMN dub_error TEXT;
ALTER TABLE videos ADD COLUMN dub_attempts INTEGER NOT NULL DEFAULT 0;
ALTER TABLE videos ADD COLUMN dub_next_attempt_at TEXT;
ALTER TABLE videos ADD COLUMN dub_requested_at TEXT;
ALTER TABLE videos ADD COLUMN stem_manual_priority INTEGER NOT NULL DEFAULT 0;
";

// V27 (#184 round G) — the ONE global live mixer console supersedes the old
// karaoke MODE + per-video dub ratio. Three new `settings` faders `mix_vokaly` /
// `mix_podklad` / `mix_dabing` are DERIVED from the old `karaoke_mode` +
// `karaoke_vocal_gain` settings (full_mix → (1,1,1); karaoke_low → (vg,1,1);
// vocals_only → (1,0,1); instrumental_only → (0,1,1); dabing always 1), then the
// two old keys are deleted and the per-video `videos.dub_mix_ratio` column is
// dropped (SQLite ≥ 3.35 `DROP COLUMN`; bundled libsqlite3-sys is ≥ 3.46). The WASM
// UI is the only client, so the in-repo API/column break is acceptable
// (mvp-philosophy). No existing data other than the two keys + the one column is
// touched.
const MIGRATION_V27: &str = "
INSERT OR REPLACE INTO settings (key, value) VALUES ('mix_vokaly',
  CASE (SELECT value FROM settings WHERE key = 'karaoke_mode')
    WHEN 'karaoke_low' THEN COALESCE((SELECT value FROM settings WHERE key = 'karaoke_vocal_gain'), '0.3')
    WHEN 'vocals_only' THEN '1'
    WHEN 'instrumental_only' THEN '0'
    ELSE '1'
  END);
INSERT OR REPLACE INTO settings (key, value) VALUES ('mix_podklad',
  CASE (SELECT value FROM settings WHERE key = 'karaoke_mode')
    WHEN 'vocals_only' THEN '0'
    ELSE '1'
  END);
INSERT OR REPLACE INTO settings (key, value) VALUES ('mix_dabing', '1');
DELETE FROM settings WHERE key IN ('karaoke_mode', 'karaoke_vocal_gain');
ALTER TABLE videos DROP COLUMN dub_mix_ratio;
";

// V28 (#184 round G1) — the ONE mixer console gains a per-KIND memory: the single
// global `mix_vokaly` / `mix_podklad` / `mix_dabing` (V27) split into a SONG memory
// and a DUB memory. The SONG pair is DERIVED from V27's `mix_vokaly` / `mix_podklad`
// (the operator's last global mix becomes the song mix); the DUB triple is SEEDED
// with the `Len dabing` default `(0, 1, 1)` — a dub video starts dub-only until
// mixed otherwise, and never doubles the original voice. The three old global keys
// are then deleted. Only settings rows are touched.
const MIGRATION_V28: &str = "
INSERT OR REPLACE INTO settings (key, value) VALUES ('mix_song_vokaly',
  COALESCE((SELECT value FROM settings WHERE key = 'mix_vokaly'), '1'));
INSERT OR REPLACE INTO settings (key, value) VALUES ('mix_song_podklad',
  COALESCE((SELECT value FROM settings WHERE key = 'mix_podklad'), '1'));
INSERT OR REPLACE INTO settings (key, value) VALUES ('mix_dub_vokaly', '0');
INSERT OR REPLACE INTO settings (key, value) VALUES ('mix_dub_podklad', '1');
INSERT OR REPLACE INTO settings (key, value) VALUES ('mix_dub_dabing', '1');
DELETE FROM settings WHERE key IN ('mix_vokaly', 'mix_podklad', 'mix_dabing');
";

// V29 (#229): the node exchange's sha256 cache. The hasher (`peer/hasher.rs`)
// hashes each artifact file once per (path, size, mtime); the catalog lists
// only hashed files, so a catalog request never reads a file.
const MIGRATION_V29: &str = "
CREATE TABLE peer_hashes (
    path TEXT PRIMARY KEY,
    size INTEGER NOT NULL,
    mtime_ms INTEGER NOT NULL,
    sha256 TEXT NOT NULL,
    hashed_at_ms INTEGER NOT NULL
);
";

// V30 (#229): ask first. `peer_waits` = since when a job of a video waits for
// a peer (the 2 h bound counts from the FIRST wait, kept until the wait ends);
// `peer_fetches` = which node an artifact came from (source = peer:<node>).
// The row's own source columns keep their meaning.
const MIGRATION_V30: &str = "
CREATE TABLE peer_waits (
    youtube_id TEXT NOT NULL,
    job TEXT NOT NULL,
    since_ms INTEGER NOT NULL,
    PRIMARY KEY (youtube_id, job)
);
CREATE TABLE peer_fetches (
    youtube_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    node TEXT NOT NULL,
    version INTEGER NOT NULL,
    sha256 TEXT NOT NULL,
    fetched_at_ms INTEGER NOT NULL,
    PRIMARY KEY (youtube_id, kind)
);
";

// V31 (#229 PP audit, comment 6054582866): a lyrics track a node made itself
// while a listed peer had the song stands in for the peer's copy, which
// replaces it once the peer has it (`peer::standin`). Back-filled once: a
// video whose audio a peer gave (a `peer_fetches` audio record) with a lyrics
// result made here (a lyrics source, no lyrics record), no dub on any row
// and no operator's mark the lyrics queue acts on (a text on a row of an
// active playlist, a reprocess flag on such a row that is not parked:
// `peer::lyrics::kept_local`'s rule, here without the pipeline version — a
// stand-in made for a video whose stale row awaits a reprocess is dropped
// by its first look), is due at once.
const MIGRATION_V31: &str = "
CREATE TABLE peer_standins (
    youtube_id TEXT NOT NULL,
    job TEXT NOT NULL,
    peer TEXT NOT NULL,
    made_at_ms INTEGER NOT NULL,
    next_check_ms INTEGER NOT NULL,
    PRIMARY KEY (youtube_id, job)
);
INSERT OR IGNORE INTO peer_standins (youtube_id, job, peer, made_at_ms, next_check_ms)
SELECT f.youtube_id, 'lyrics', f.node, CAST(strftime('%s', 'now') AS INTEGER) * 1000, 0
FROM peer_fetches f
WHERE f.kind = 'audio'
  AND EXISTS (SELECT 1 FROM videos v WHERE v.youtube_id = f.youtube_id
      AND v.lyrics_source IS NOT NULL)
  AND NOT EXISTS (SELECT 1 FROM peer_fetches l WHERE l.youtube_id = f.youtube_id
      AND l.kind = 'lyrics')
  AND NOT EXISTS (SELECT 1 FROM videos o WHERE o.youtube_id = f.youtube_id
      AND (o.dub_requested = 1 OR o.lyrics_source = 'gemini-live-translate'
           OR (EXISTS (SELECT 1 FROM playlists p WHERE p.id = o.playlist_id AND p.is_active = 1)
               AND (TRIM(COALESCE(o.lyrics_override_text, '')) != ''
                    OR (o.lyrics_manual_priority != 0
                        AND (o.lyrics_source IS NULL OR o.lyrics_source NOT IN
                             ('failed', 'empty', 'no_source', 'asr_gap', 'unsupported_source')))))))
";

// #233 ruling 4 (after release 0.74.0 put the output list on main, SNV and
// PP): #210's three VBAN keys are no settings any more. Deleted where the
// list exists (every box that ran the list's first start); a box with no
// list keeps them for its outputs' one-time move
// (`playback::audio_out_migrate`, which deletes them once it wrote the list).
const MIGRATION_V32: &str = "
DELETE FROM settings
WHERE key IN ('vban_enabled', 'vban_stream_name', 'vban_targets')
  AND EXISTS (SELECT 1 FROM settings WHERE key = 'audio_outputs')
";

// V33 (#242) — a playlist's own sound: its volume in dB and its parametric EQ
// (`sp_core::audio_fx::EqBand` list as JSON), set by the owner per playlist
// and node. The defaults leave every playlist's audio untouched.
const MIGRATION_V33: &str = "
ALTER TABLE playlists ADD COLUMN audio_gain_db REAL NOT NULL DEFAULT 0;
ALTER TABLE playlists ADD COLUMN audio_eq TEXT NOT NULL DEFAULT '[]';
";

// V34 (#223 S9b, D8) — what a download really fetched: yt-dlp's format id,
// the codec, the size and the frame rate of the video stream (its
// `--print after_move:`). NULL for every song downloaded before, or fetched
// from a peer.
const MIGRATION_V34: &str = "
ALTER TABLE videos ADD COLUMN video_format_id TEXT;
ALTER TABLE videos ADD COLUMN video_codec TEXT;
ALTER TABLE videos ADD COLUMN video_width INTEGER;
ALTER TABLE videos ADD COLUMN video_height INTEGER;
ALTER TABLE videos ADD COLUMN video_fps REAL;
";

/// #223 S11: a song's in-place video upgrade, written on every row of the
/// video (`video_upgrade::record`): the cap it was checked at, what came of
/// it (`upgraded`, `no_better`, `failed: …`) and when (ms since the epoch).
/// NULL = never checked.
const MIGRATION_V35: &str = "
ALTER TABLE videos ADD COLUMN video_upgrade_cap INTEGER;
ALTER TABLE videos ADD COLUMN video_upgrade_state TEXT;
ALTER TABLE videos ADD COLUMN video_upgrade_at INTEGER;
";

/// #250: the register check of a video's lyrics track, on every row of the
/// video (`models_register::stamp_register`): the check's version (0 = never
/// checked, so the stale pass checks it) and its verdict (`ok`, `fixed`,
/// `flagged`, `refused`; NULL = none recorded).
const MIGRATION_V36: &str = "
ALTER TABLE videos ADD COLUMN lyrics_register_version INTEGER NOT NULL DEFAULT 0;
ALTER TABLE videos ADD COLUMN lyrics_register_verdict TEXT;
";

/// #229 follow-up: a playlist's current song, remembered across a restart
/// for Loop mode (`playlist::loop_memory`). NULL = none yet.
const MIGRATION_V37: &str = "
ALTER TABLE playlists ADD COLUMN loop_video_id INTEGER;
";

/// #257: the audio fault ledger (`crate::audio_faults`): one row per fault
/// step of an audio path (`path` = `program`, `out:<id>`, `loop:<id>`,
/// `pipeline:<id>`), `severity` `loss` / `risk` / `info` (a start) /
/// `meter`, `amount` its count or magnitude, `detail` the path's name. Kept
/// 90 days, read by time and by path.
const MIGRATION_V38: &str = "
CREATE TABLE IF NOT EXISTS audio_faults (
    ts_ms INTEGER NOT NULL,
    path TEXT NOT NULL,
    kind TEXT NOT NULL,
    severity TEXT NOT NULL,
    amount INTEGER NOT NULL,
    detail TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS idx_audio_faults_ts ON audio_faults (ts_ms);
CREATE INDEX IF NOT EXISTS idx_audio_faults_path_ts ON audio_faults (path, ts_ms);
";

/// #257 lane 2: a path's `clean_since_ms` looks beyond the asked window,
/// at its newest loss and first start over the 90 days kept
/// (`audio_faults::store::clean_marks`): read by severity, so the query
/// touches the loss and start rows only, never a loop check's meters.
const MIGRATION_V39: &str = "
CREATE INDEX IF NOT EXISTS idx_audio_faults_severity_path_ts
    ON audio_faults (severity, path, ts_ms);
";

/// #260: when a row's song left its YouTube playlist (UTC ms; NULL = it is
/// in it). The playlist sync sets it and clears it again for a song put back
/// (`playlist::membership`); a marked row is never picked, listed or
/// processed, and the retention deletes it a year later
/// (`playlist::retention`, which reads the marked rows by this index).
const MIGRATION_V40: &str = "
ALTER TABLE videos ADD COLUMN removed_at INTEGER;
CREATE INDEX IF NOT EXISTS idx_videos_removed_at ON videos (removed_at)
    WHERE removed_at IS NOT NULL;
";

/// #263: an error on a row that serves no lyrics is a deferral now
/// (`lyrics::worker_outcome::fail_song`); it used to park the row
/// `no_source` at the current pipeline version, which no lyrics queue takes
/// until a bump (SNV: Joy since 15.9.2026, I Gotta Praise since 25.9.2026).
/// Every such row gets one more pass, on every node: its sentinel, attempts
/// and backoff cleared, nothing else. Never `unsupported_source` (the 30-min
/// policy), `asr_gap` (an empty transcript), the older `failed` / `empty`,
/// or a row that serves lyrics.
const MIGRATION_V41: &str = "
UPDATE videos SET lyrics_source = NULL, lyrics_attempts = 0, lyrics_next_attempt_at = NULL
WHERE lyrics_source = 'no_source' AND COALESCE(has_lyrics, 0) = 0
";

/// #256: the dashboard's usage log (`db::models_ui_usage`): one row per
/// recorded use — `ts_ms` by the browser's clock, the dashboard `page`, the
/// `control` (its `data-testid`, else `<tag>`; empty for a page view), the
/// `kind` (`click` / `change` / `submit` / `page`) and `on_air_source`, the
/// program's source when the batch arrived (a playlist id, -1 the NDI input,
/// -2 Blank, NULL before the first selection). Kept 400 days, read and
/// pruned by time.
const MIGRATION_V42: &str = "
CREATE TABLE IF NOT EXISTS ui_usage (
    ts_ms INTEGER NOT NULL,
    page TEXT NOT NULL,
    control TEXT NOT NULL,
    kind TEXT NOT NULL,
    on_air_source INTEGER
);
CREATE INDEX IF NOT EXISTS idx_ui_usage_ts ON ui_usage (ts_ms);
";

/// #261 (no infinite archive):
///
/// - `resolume_clip_mappings` goes: no code ever wrote it (V1's).
/// - `play_history` gets an index by video, then playlist: the foreign
///   key's cascade and the video upgrade's retention look a video up, the
///   rotation counts a playlist's own plays of it, and the daily bound
///   (`playlist::history_bound`) keeps the latest row per playlist and video.
/// - `videos` gets an index by YouTube id: the daily `peer::leftovers` pass
///   looks every exchange record's video up by it (without it, a scan of
///   `videos` per record held the write lock for seconds), as do the
///   exchange's per-video reads.
/// - `playlists.deactivated_at` (UTC ms; NULL = active): a deactivation
///   marks the playlist's rows `removed_at` with this value (a row already
///   marked keeps its mark), so #260's retention deletes them a year later;
///   a reactivation clears exactly those marks (`removed_at =` it), never
///   the sync's earlier ones (`db::models_membership::deactivate` /
///   `reactivate`). Back-filled once for every playlist inactive now, never
///   the test item's.
const MIGRATION_V43: &str = "
DROP TABLE IF EXISTS resolume_clip_mappings;
CREATE INDEX IF NOT EXISTS idx_play_history_video ON play_history (video_id, playlist_id);
CREATE INDEX IF NOT EXISTS idx_videos_youtube ON videos (youtube_id);
ALTER TABLE playlists ADD COLUMN deactivated_at INTEGER;
UPDATE playlists SET deactivated_at = CAST(strftime('%s', 'now') AS INTEGER) * 1000
WHERE is_active = 0 AND kind != 'test';
UPDATE videos SET removed_at = (SELECT p.deactivated_at FROM playlists p WHERE p.id = videos.playlist_id)
WHERE removed_at IS NULL
  AND playlist_id IN (SELECT id FROM playlists WHERE deactivated_at IS NOT NULL)
";

/// V44 (#265): the node's song block list. A song blocked here (by its
/// YouTube id, `title` = the wall's text when it was blocked, the FIRST
/// block's time kept) is never picked automatically on this node
/// (`pickable_row!`); the node exchange carries no blocks.
const MIGRATION_V44: &str = "
CREATE TABLE IF NOT EXISTS blocked_songs (
    youtube_id TEXT PRIMARY KEY,
    blocked_at_ms INTEGER NOT NULL,
    title TEXT NOT NULL
)
";

/// V45 (#321): the text AI's settings no code reads since every text task
/// went to OpenRouter — the Claude proxy's `ai_model` / `ai_api_url` and the
/// per-task transport choice `ai_provider_<task>`. A settings PATCH refuses
/// them (`sp_core::ai_tasks::checked_setting`), so nothing re-creates them.
const MIGRATION_V45: &str = "
DELETE FROM settings
WHERE key IN ('ai_model', 'ai_api_url') OR key GLOB 'ai_provider_*'
";

/// V46 (#355): another node's copy of each playlist's sound (profile `pp`,
/// pushed by PP) + one receipt per profile (when, from whom, what matched).
#[path = "migration_v47.rs"]
mod migration_v47;

const MIGRATION_V46: &str = "
CREATE TABLE IF NOT EXISTS playlist_fx_profiles (
    playlist_id INTEGER NOT NULL REFERENCES playlists(id) ON DELETE CASCADE,
    profile TEXT NOT NULL,
    audio_gain_db REAL NOT NULL,
    audio_eq TEXT NOT NULL,
    received_at_ms INTEGER NOT NULL,
    from_node TEXT NOT NULL,
    PRIMARY KEY (playlist_id, profile)
);
CREATE TABLE IF NOT EXISTS playlist_fx_receipts (
    profile TEXT PRIMARY KEY,
    from_node TEXT NOT NULL,
    received_at_ms INTEGER NOT NULL,
    matched INTEGER NOT NULL,
    unmatched TEXT NOT NULL DEFAULT '[]'
)
";

/// Connection-pool tuning for the FILE-backed pool (#184 round A).
///
/// WAL + NORMAL synchronous remove reader/writer blocking for this
/// single-process app, a 5 s busy timeout lets a contended writer WAIT instead
/// of erroring, and a 2 s acquire timeout BOUNDS every handler's worst case
/// (sqlx defaults `acquire_timeout` to 30 s — the reported dub-mix stall, where
/// the workers + polls held connections and the DB write parked in `acquire()`).
/// Pure so the exact values are unit-tested. Not applicable to `:memory:` (WAL
/// needs a file), so [`create_memory_pool`] does NOT use it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolTuning {
    pub journal_mode: SqliteJournalMode,
    pub synchronous: SqliteSynchronous,
    pub busy_timeout: Duration,
    pub acquire_timeout: Duration,
}

/// The tuning [`create_pool`] applies. See [`PoolTuning`].
pub fn pool_tuning() -> PoolTuning {
    PoolTuning {
        journal_mode: SqliteJournalMode::Wal,
        synchronous: SqliteSynchronous::Normal,
        busy_timeout: Duration::from_secs(5),
        // Bounded — never sqlx's 30 s default (the dub-mix stall).
        acquire_timeout: Duration::from_secs(2),
    }
}

/// Create a connection pool backed by a file, hardened per [`pool_tuning`]:
/// WAL + NORMAL synchronous + a 5 s busy timeout on the connection, and a 2 s
/// acquire timeout on the pool — so a contended write never parks a request for
/// 30 s (#184 round A).
pub async fn create_pool(path: &str) -> Result<SqlitePool, sqlx::Error> {
    let t = pool_tuning();
    let opts = SqliteConnectOptions::from_str(path)?
        .create_if_missing(true)
        .foreign_keys(true)
        .journal_mode(t.journal_mode)
        .synchronous(t.synchronous)
        .busy_timeout(t.busy_timeout);
    SqlitePoolOptions::new()
        .max_connections(5)
        .acquire_timeout(t.acquire_timeout)
        .connect_with(opts)
        .await
}

/// Create an in-memory pool (for tests).
pub async fn create_memory_pool() -> Result<SqlitePool, sqlx::Error> {
    let opts = SqliteConnectOptions::from_str("sqlite::memory:")?.foreign_keys(true);
    // Single connection so the in-memory DB persists for the pool's lifetime.
    SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(opts)
        .await
}

/// Run all pending migrations inside transactions.
pub async fn run_migrations(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    // Ensure the schema_version table exists.
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS schema_version (
            version INTEGER PRIMARY KEY,
            applied_at TEXT NOT NULL DEFAULT (datetime('now'))
        )",
    )
    .execute(pool)
    .await?;

    for &(version, sql) in MIGRATIONS {
        let row = sqlx::query("SELECT version FROM schema_version WHERE version = ?")
            .bind(version)
            .fetch_optional(pool)
            .await?;
        if row.is_some() {
            continue; // already applied
        }

        // Execute each statement in a transaction.
        let mut tx = pool.begin().await?;
        for stmt in sql.split(';') {
            let stmt = stmt.trim();
            if stmt.is_empty() {
                continue;
            }
            sqlx::query(stmt).execute(&mut *tx).await?;
        }
        sqlx::query("INSERT INTO schema_version (version) VALUES (?)")
            .bind(version)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
    }

    Ok(())
}

/// Helper: return current schema version (0 if no migrations applied).
pub async fn current_schema_version(pool: &SqlitePool) -> Result<i32, sqlx::Error> {
    let row = sqlx::query("SELECT COALESCE(MAX(version), 0) AS v FROM schema_version")
        .fetch_one(pool)
        .await?;
    Ok(row.get("v"))
}

#[path = "mod_test_helpers.rs"]
#[cfg(test)]
mod test_helpers;

#[path = "mod_tests.rs"]
#[cfg(test)]
mod tests;

#[path = "mod_tests_v18.rs"]
#[cfg(test)]
mod tests_v18;

#[path = "mod_tests_v19.rs"]
#[cfg(test)]
mod tests_v19;

#[path = "mod_tests_v20.rs"]
#[cfg(test)]
mod tests_v20;

#[path = "mod_tests_v21.rs"]
#[cfg(test)]
mod tests_v21;

#[path = "mod_tests_v22.rs"]
#[cfg(test)]
mod tests_v22;

#[path = "mod_tests_v23.rs"]
#[cfg(test)]
mod tests_v23;

#[path = "mod_tests_v24.rs"]
#[cfg(test)]
mod tests_v24;

#[path = "mod_tests_v26.rs"]
#[cfg(test)]
mod tests_v26;

#[path = "mod_tests_v27.rs"]
#[cfg(test)]
mod tests_v27;

#[path = "mod_tests_v28.rs"]
#[cfg(test)]
mod tests_v28;

#[path = "mod_tests_v29.rs"]
#[cfg(test)]
mod tests_v29;

#[path = "mod_tests_v30.rs"]
#[cfg(test)]
mod tests_v30;

#[path = "mod_tests_v31.rs"]
#[cfg(test)]
mod tests_v31;

#[path = "mod_tests_v32.rs"]
#[cfg(test)]
mod tests_v32;

#[path = "mod_tests_v33.rs"]
#[cfg(test)]
mod tests_v33;
#[path = "mod_tests_v34.rs"]
#[cfg(test)]
mod tests_v34;
#[path = "mod_tests_v35.rs"]
#[cfg(test)]
mod tests_v35;
#[path = "mod_tests_v36.rs"]
#[cfg(test)]
mod tests_v36;
#[path = "mod_tests_v37.rs"]
#[cfg(test)]
mod tests_v37;
#[path = "mod_tests_v38.rs"]
#[cfg(test)]
mod tests_v38;
#[path = "mod_tests_v39.rs"]
#[cfg(test)]
mod tests_v39;
#[path = "mod_tests_v40.rs"]
#[cfg(test)]
mod tests_v40;
#[path = "mod_tests_v41.rs"]
#[cfg(test)]
mod tests_v41;
#[path = "mod_tests_v42.rs"]
#[cfg(test)]
mod tests_v42;
#[path = "mod_tests_v43.rs"]
#[cfg(test)]
mod tests_v43;
#[path = "mod_tests_v44.rs"]
#[cfg(test)]
mod tests_v44;
#[path = "mod_tests_v45.rs"]
#[cfg(test)]
mod tests_v45;
#[path = "mod_tests_v46.rs"]
#[cfg(test)]
mod tests_v46;

#[path = "mod_tests_pool.rs"]
#[cfg(test)]
mod tests_pool;
