//! #355: the wire of `PUT /api/v1/peer/playlist-fx` — PP pushes every one
//! of its playlists' sound (volume + EQ, #242) to SNV.
//!
//! The body comes from a peer, so it is parsed strictly and typed all the
//! way (`rust-workspace.md`: never through `serde_json::Value`): the outer
//! object into `{node, playlists: [RawValue]}`, then each entry on its own
//! into [`PushedPlaylist`], so a refusal names the entry
//! (`playlists[3] (ytfast): …`). Unknown fields are refused, every limit is
//! checked (`sp_core::audio_fx::validate`, a name, a playlist id), and a
//! refusal names keys and positions only (a parse error gives line and
//! column, never serde's text, which can quote the input).
//!
//! #389 review: the body also carries the pushing node's global
//! presentation gain (`presentation_gain_db`, within the volume's limits;
//! absent = 0 dB, a node from before it), which the receiving node plays on
//! the presentations that take PP's copy (`playlist_fx_profile`). At 0 dB
//! the field is not sent, so a node from before it (strict, it refuses an
//! unknown field) still takes the push of a newer one: SNV left on an older
//! release (a PP-only dispatch, a rollback) refuses only a PP whose gain is
//! set.

use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use sp_core::audio_fx::{EqBand, GAIN_MAX_DB, GAIN_MIN_DB, PlaylistFx, validate};
use sp_core::audio_fx_profile::valid_playlist_id;

use super::config::valid_name;

/// The route.
pub const PATH: &str = "/api/v1/peer/playlist-fx";
/// The largest body taken (a full push of 64 playlists of 8 bands is ~60 KiB).
pub const MAX_BODY: usize = 256 << 10;
/// The most playlists one push may carry.
pub const MAX_PLAYLISTS: usize = 256;
/// The longest playlist name taken, in characters.
pub const MAX_NAME_CHARS: usize = 200;

/// One playlist of the pushing node.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PushedPlaylist {
    /// Its YouTube playlist id (`sp_core::audio_fx_profile::youtube_playlist_id`).
    pub youtube_playlist_id: Option<String>,
    pub name: String,
    pub audio_gain_db: f64,
    pub audio_eq: Vec<EqBand>,
}

impl PushedPlaylist {
    pub fn fx(&self) -> PlaylistFx {
        PlaylistFx {
            gain_db: self.audio_gain_db,
            eq: self.audio_eq.clone(),
        }
    }
}

/// The body the pushing node sends.
#[derive(Debug, Serialize)]
pub struct PushBody<'a> {
    pub node: &'a str,
    /// #389 review: its global presentation gain (dB); not sent at 0.
    #[serde(skip_serializing_if = "no_gain")]
    pub presentation_gain_db: f64,
    pub playlists: &'a [PushedPlaylist],
}

/// Whether a gain is none (0 dB), so the body leaves it out.
fn no_gain(gain: &f64) -> bool {
    *gain == 0.0
}

/// A push, parsed and checked.
#[derive(Debug, Clone, PartialEq)]
pub struct Push {
    pub node: String,
    /// #389 review: the pushing node's global presentation gain (0 = none).
    pub presentation_gain_db: f64,
    pub playlists: Vec<PushedPlaylist>,
}

/// The receiving node's answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PushAnswer {
    pub matched: usize,
    pub unmatched: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBody {
    node: String,
    #[serde(default)]
    presentation_gain_db: f64,
    playlists: Vec<Box<RawValue>>,
}

fn where_in(e: &serde_json::Error) -> String {
    format!("line {} column {}", e.line(), e.column())
}

/// The body, or why it is refused.
pub fn parse(body: &[u8]) -> Result<Push, String> {
    if body.len() > MAX_BODY {
        return Err(format!("the body is over {MAX_BODY} bytes"));
    }
    let raw: RawBody = serde_json::from_slice(body)
        .map_err(|e| format!("push body does not read ({})", where_in(&e)))?;
    if !valid_name(&raw.node) {
        return Err("node must be 1-32 of a-z, 0-9 and -".to_string());
    }
    if !(GAIN_MIN_DB..=GAIN_MAX_DB).contains(&raw.presentation_gain_db) {
        return Err(format!(
            "presentation_gain_db must be a number of dB from {GAIN_MIN_DB} to {GAIN_MAX_DB}"
        ));
    }
    if raw.playlists.len() > MAX_PLAYLISTS {
        return Err(format!("more than {MAX_PLAYLISTS} playlists"));
    }
    let mut playlists = Vec::with_capacity(raw.playlists.len());
    for (i, entry) in raw.playlists.iter().enumerate() {
        let p: PushedPlaylist = serde_json::from_str(entry.get())
            .map_err(|e| format!("playlists[{i}] does not read ({})", where_in(&e)))?;
        let chars = p.name.chars().count();
        if p.name.trim().is_empty()
            || chars > MAX_NAME_CHARS
            || p.name.chars().any(char::is_control)
        {
            return Err(format!(
                "playlists[{i}]: name must be 1-{MAX_NAME_CHARS} characters, no control character"
            ));
        }
        if p.youtube_playlist_id
            .as_deref()
            .is_some_and(|id| !valid_playlist_id(id))
        {
            return Err(format!(
                "playlists[{i}]: youtube_playlist_id is not a playlist id"
            ));
        }
        validate(&p.fx()).map_err(|e| format!("playlists[{i}]: {e}"))?;
        playlists.push(p);
    }
    Ok(Push {
        node: raw.node,
        presentation_gain_db: raw.presentation_gain_db,
        playlists,
    })
}

#[cfg(test)]
#[path = "playlist_fx_wire_tests.rs"]
mod tests;
