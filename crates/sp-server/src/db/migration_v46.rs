//! V46 (#355): another node's copy of each playlist's sound (profile `pp`,
//! pushed by PP) + one receipt per profile (when, from whom, what matched).

pub(super) const MIGRATION_V46: &str = "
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
