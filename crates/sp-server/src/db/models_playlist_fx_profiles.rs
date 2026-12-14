//! #355: another node's copy of each playlist's sound (V46).
//!
//! - `playlist_fx_profiles`: one row per (playlist, profile) — today only
//!   profile `pp`, the set PP's SongPlayer pushed. A row that does not read
//!   or validate plays untouched, with a WARN (`row_fx`, as for the rows'
//!   own set).
//! - `playlist_fx_receipts`: one row per profile — who pushed it, when, how
//!   many playlists matched and the names that did not; V50 (#389 review):
//!   the pushing node's global presentation gain ([`pushed_presentation_gain`]).
//!
//! A push REPLACES its profile whole ([`replace_profile`], one transaction):
//! a playlist PP no longer sends loses its copy.
//!
//! #358: profile [`PROFILE_PP_EDIT`] holds this node's edits under the PP
//! profile ([`set_copy`]); a switch into `pp` drops them ([`clear_profile`]),
//! so PP's copy is loaded again. A push never touches them.

use sp_core::audio_fx::PlaylistFx;
use sp_core::audio_fx_profile::{LocalPlaylist, youtube_playlist_id};
use sqlx::SqlitePool;
use tracing::warn;

use super::models_playlist_fx::row_fx;

/// The profile PP's pushed set is stored as.
pub const PROFILE_PP: &str = "pp";

/// #358: this node's own edits made while the PP profile plays (the
/// working set the switch into `pp` loads afresh from PP's copy).
pub const PROFILE_PP_EDIT: &str = "pp_edit";

/// One playlist's copy of a profile.
#[derive(Debug, Clone, PartialEq)]
pub struct ProfileCopy {
    pub playlist_id: i64,
    pub fx: PlaylistFx,
    pub received_at_ms: i64,
    pub from_node: String,
}

/// A profile's last push.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Receipt {
    pub from_node: String,
    pub received_at_ms: i64,
    pub matched: usize,
    pub unmatched: Vec<String>,
}

type CopyRow = (i64, f64, String, i64, String);

fn copy_from(row: CopyRow) -> ProfileCopy {
    let (playlist_id, gain, eq, received_at_ms, from_node) = row;
    ProfileCopy {
        playlist_id,
        fx: row_fx(playlist_id, gain, &eq),
        received_at_ms,
        from_node,
    }
}

/// Every copy of `profile`, by playlist id ascending.
pub async fn copies(pool: &SqlitePool, profile: &str) -> Result<Vec<ProfileCopy>, sqlx::Error> {
    let rows: Vec<CopyRow> = sqlx::query_as(
        "SELECT playlist_id, audio_gain_db, audio_eq, received_at_ms, from_node \
         FROM playlist_fx_profiles WHERE profile = ? ORDER BY playlist_id",
    )
    .bind(profile)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(copy_from).collect())
}

/// `playlist_id`'s copy of `profile`, if it has one.
pub async fn copy_of(
    pool: &SqlitePool,
    playlist_id: i64,
    profile: &str,
) -> Result<Option<ProfileCopy>, sqlx::Error> {
    let row: Option<CopyRow> = sqlx::query_as(
        "SELECT playlist_id, audio_gain_db, audio_eq, received_at_ms, from_node \
         FROM playlist_fx_profiles WHERE playlist_id = ? AND profile = ?",
    )
    .bind(playlist_id)
    .bind(profile)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(copy_from))
}

/// Replace `profile` whole: its copies become `matched` (playlist id, the
/// validated sound), its receipt says `from_node`, `at_ms` and `unmatched`.
pub async fn replace_profile(
    pool: &SqlitePool,
    profile: &str,
    from_node: &str,
    at_ms: i64,
    presentation_gain_db: f64,
    matched: &[(i64, PlaylistFx)],
    unmatched: &[String],
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM playlist_fx_profiles WHERE profile = ?")
        .bind(profile)
        .execute(&mut *tx)
        .await?;
    for (playlist_id, fx) in matched {
        let eq = serde_json::to_string(&fx.eq).unwrap_or_else(|_| "[]".to_string());
        sqlx::query(
            "INSERT INTO playlist_fx_profiles \
             (playlist_id, profile, audio_gain_db, audio_eq, received_at_ms, from_node) \
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(playlist_id)
        .bind(profile)
        .bind(fx.gain_db)
        .bind(eq)
        .bind(at_ms)
        .bind(from_node)
        .execute(&mut *tx)
        .await?;
    }
    let unmatched = serde_json::to_string(unmatched).unwrap_or_else(|_| "[]".to_string());
    sqlx::query(
        "INSERT INTO playlist_fx_receipts \
         (profile, from_node, received_at_ms, matched, unmatched, presentation_gain_db) \
         VALUES (?, ?, ?, ?, ?, ?) \
         ON CONFLICT(profile) DO UPDATE SET from_node = excluded.from_node, \
         received_at_ms = excluded.received_at_ms, matched = excluded.matched, \
         unmatched = excluded.unmatched, presentation_gain_db = excluded.presentation_gain_db",
    )
    .bind(profile)
    .bind(from_node)
    .bind(at_ms)
    .bind(matched.len() as i64)
    .bind(unmatched)
    .bind(presentation_gain_db)
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

/// #358: write `playlist_id`'s copy of `profile` (one row, replaced).
pub async fn set_copy(
    pool: &SqlitePool,
    playlist_id: i64,
    profile: &str,
    fx: &PlaylistFx,
    at_ms: i64,
    from_node: &str,
) -> Result<(), sqlx::Error> {
    let eq = serde_json::to_string(&fx.eq).unwrap_or_else(|_| "[]".to_string());
    sqlx::query(
        "INSERT INTO playlist_fx_profiles \
         (playlist_id, profile, audio_gain_db, audio_eq, received_at_ms, from_node) \
         VALUES (?, ?, ?, ?, ?, ?) \
         ON CONFLICT(playlist_id, profile) DO UPDATE SET audio_gain_db = excluded.audio_gain_db, \
         audio_eq = excluded.audio_eq, received_at_ms = excluded.received_at_ms, \
         from_node = excluded.from_node",
    )
    .bind(playlist_id)
    .bind(profile)
    .bind(fx.gain_db)
    .bind(eq)
    .bind(at_ms)
    .bind(from_node)
    .execute(pool)
    .await?;
    Ok(())
}

/// #358: drop every copy of `profile`; how many went.
pub async fn clear_profile(pool: &SqlitePool, profile: &str) -> Result<u64, sqlx::Error> {
    let done = sqlx::query("DELETE FROM playlist_fx_profiles WHERE profile = ?")
        .bind(profile)
        .execute(pool)
        .await?;
    Ok(done.rows_affected())
}

/// #389 review: the global presentation gain of `profile`'s last push
/// (0 dB with none, or from a node before V50).
pub async fn pushed_presentation_gain(
    pool: &SqlitePool,
    profile: &str,
) -> Result<f64, sqlx::Error> {
    let gain: Option<f64> = sqlx::query_scalar(
        "SELECT presentation_gain_db FROM playlist_fx_receipts WHERE profile = ?",
    )
    .bind(profile)
    .fetch_optional(pool)
    .await?;
    Ok(gain.unwrap_or(0.0))
}

/// `profile`'s last push, if one came.
pub async fn receipt(pool: &SqlitePool, profile: &str) -> Result<Option<Receipt>, sqlx::Error> {
    let row: Option<(String, i64, i64, String)> = sqlx::query_as(
        "SELECT from_node, received_at_ms, matched, unmatched FROM playlist_fx_receipts \
         WHERE profile = ?",
    )
    .bind(profile)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(from_node, received_at_ms, matched, unmatched)| {
        let unmatched = serde_json::from_str::<Vec<String>>(&unmatched).unwrap_or_else(|e| {
            warn!(profile, %e, "playlist sound receipt: the unmatched names do not read");
            Vec::new()
        });
        Receipt {
            from_node,
            received_at_ms,
            matched: usize::try_from(matched).unwrap_or(0),
            unmatched,
        }
    }))
}

/// This node's playlists as a push is matched against them (the kind-`test`
/// playlist left out), by id ascending.
pub async fn local_playlists(pool: &SqlitePool) -> Result<Vec<LocalPlaylist>, sqlx::Error> {
    let rows: Vec<(i64, String, String)> = sqlx::query_as(
        "SELECT id, name, youtube_url FROM playlists WHERE kind IS NOT 'test' ORDER BY id",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, name, url)| LocalPlaylist {
            id,
            youtube_playlist_id: youtube_playlist_id(&url),
            name,
        })
        .collect())
}

#[cfg(test)]
#[path = "models_playlist_fx_profiles_tests.rs"]
mod tests;
