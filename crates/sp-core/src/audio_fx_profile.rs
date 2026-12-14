//! #355: which set of playlist sounds (volume + EQ, #242) a node plays.
//!
//! The owner's ruling (28.11.2026): at a joint SNV + PP event SNV's
//! SongPlayer plays into PP's LV1, and then EVERY playlist sounds as PP's
//! SongPlayer has it set — on all of SNV's outputs. In the normal SNV mode
//! nothing changes.
//!
//! - ONE node setting, `audio_fx_profile`: `snv` (the default; unset or
//!   blank reads `snv`) or `pp`, read live ([`profile`]). Any other stored
//!   value reads `snv` (the node's own sound is the safe one); the settings
//!   PATCH takes only `""`, `snv` or `pp` ([`checked`]).
//! - PP pushes its set to SNV's peer API (`PUT /api/v1/peer/playlist-fx`);
//!   a pushed playlist is matched to one of SNV's by its YouTube playlist
//!   id ([`youtube_playlist_id`], from the row's URL), else by its exact
//!   name ([`match_playlist`]).
//! - The status block [`FxProfileStatus`] (`/api/v1/status.audio_fx_profile`)
//!   says which set plays, when PP's set last came and what did not match;
//!   Nastavenia shows it in Slovak ([`received_sk`], [`missing_sk`]).

use serde::{Deserialize, Serialize};

/// The setting's key.
pub const SETTING_AUDIO_FX_PROFILE: &str = "audio_fx_profile";

/// The set a node plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FxProfile {
    /// The node's own set (the playlists' rows).
    #[default]
    Snv,
    /// The copy PP pushed (a playlist without one keeps its own).
    Pp,
}

impl FxProfile {
    /// Both, in Nastavenia's order.
    pub const ALL: [FxProfile; 2] = [FxProfile::Snv, FxProfile::Pp];

    /// The stored value.
    pub fn as_str(self) -> &'static str {
        match self {
            FxProfile::Snv => "snv",
            FxProfile::Pp => "pp",
        }
    }

    /// Nastavenia's option text.
    pub fn label_sk(self) -> &'static str {
        match self {
            FxProfile::Snv => "SNV (vlastné nastavenie)",
            FxProfile::Pp => "Spoločná akcia s PP (nastavenie z PP)",
        }
    }
}

/// Nastavenia's field label.
pub const LABEL_SK: &str = "Zvuk playlistov";

/// Nastavenia's tooltip.
pub const TOOLTIP_SK: &str = "Hlasitosť a ekvalizér každého playlistu. Pri spoločnej akcii s PP \
     hrá MediaPlayer na všetky výstupy s nastavením, ktoré má PP; prepnutie ho načíta a dá sa \
     ďalej upravovať (nastavenie SNV ostáva). Playlist, ktorý PP neposlalo, začína od \
     nastavenia SNV.";

/// #358: the note on the Dashboard's sound panel while the PP set plays
/// (PP's copy, loaded at the switch, or an edit of it made here).
pub const PANEL_PP_SK: &str = "Spoločná akcia s PP: hrá nastavenie z PP, načítané pri prepnutí. \
     Úpravy platia len pre spoločnú akciu, nastavenie SNV ostáva.";

/// #358: the note on the panel under the PP set for a playlist PP did not
/// send (it starts from SNV's values).
pub const PANEL_NO_COPY_SK: &str = "Spoločná akcia s PP: PP tento playlist neposlalo — úpravy \
     platia len pre spoločnú akciu, nastavenie SNV ostáva.";

/// The stored `audio_fx_profile` read: `pp` (trimmed, any case) = [`FxProfile::Pp`];
/// unset, blank or any other value = [`FxProfile::Snv`].
pub fn profile(raw: Option<&str>) -> FxProfile {
    match raw {
        Some(v) if v.trim().eq_ignore_ascii_case("pp") => FxProfile::Pp,
        _ => FxProfile::Snv,
    }
}

/// The settings PATCH check: `audio_fx_profile` takes `""`, `snv` or `pp`
/// (trimmed, any case; stored lower case); anything else is refused with the
/// reason. Every other key passes unchanged.
pub fn checked(key: &str, value: &str) -> Result<String, String> {
    if key != SETTING_AUDIO_FX_PROFILE {
        return Ok(value.to_string());
    }
    let v = value.trim().to_ascii_lowercase();
    match v.as_str() {
        "" | "snv" | "pp" => Ok(v),
        _ => Err(format!("{SETTING_AUDIO_FX_PROFILE} must be snv or pp")),
    }
}

/// What a Nastavenia save sends: the chosen profile only when it differs
/// from the one the page loaded (`loaded`, read by [`profile`]), else nothing.
pub fn profile_to_send(loaded: Option<&str>, chosen: FxProfile) -> Option<String> {
    (profile(loaded) != chosen).then(|| chosen.as_str().to_string())
}

/// The longest YouTube playlist id taken (real ones are 13-64 characters).
pub const MAX_PLAYLIST_ID_LEN: usize = 64;

/// The YouTube playlist id of a playlist URL: the `list` query value
/// (`https://www.youtube.com/playlist?list=PLx…`, also `watch?v=…&list=…`),
/// when it is 2..=64 of `A-Z a-z 0-9 _ -`; `None` otherwise.
pub fn youtube_playlist_id(url: &str) -> Option<String> {
    let query = url.split_once('?')?.1;
    let query = query.split('#').next().unwrap_or("");
    let value = query
        .split('&')
        .find_map(|pair| pair.strip_prefix("list="))?;
    valid_playlist_id(value).then(|| value.to_string())
}

/// 2..=64 of `A-Z a-z 0-9 _ -`.
pub fn valid_playlist_id(id: &str) -> bool {
    (2..=MAX_PLAYLIST_ID_LEN).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// One of this node's playlists, as the matcher reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalPlaylist {
    pub id: i64,
    pub youtube_playlist_id: Option<String>,
    pub name: String,
}

/// The local playlist a pushed one is: the ONE whose YouTube playlist id is
/// the pushed id; several with that id = the one of them with the exact
/// name, else none; no such id (or the push names none) = the ONE with the
/// exact name. Ambiguous = `None`.
pub fn match_playlist(
    pushed_id: Option<&str>,
    pushed_name: &str,
    local: &[LocalPlaylist],
) -> Option<i64> {
    let by_name = |list: &[&LocalPlaylist]| -> Option<i64> {
        let mut named = list.iter().filter(|p| p.name == pushed_name);
        match (named.next(), named.next()) {
            (Some(p), None) => Some(p.id),
            _ => None,
        }
    };
    if let Some(id) = pushed_id {
        let same: Vec<&LocalPlaylist> = local
            .iter()
            .filter(|p| p.youtube_playlist_id.as_deref() == Some(id))
            .collect();
        match same.len() {
            0 => {}
            1 => return Some(same[0].id),
            _ => return by_name(&same),
        }
    }
    let all: Vec<&LocalPlaylist> = local.iter().collect();
    by_name(&all)
}

/// The last push this node SENT (a PP-side fact).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FxPushStatus {
    /// The peer it went to (`snv`).
    pub peer: String,
    pub at_ms: i64,
    pub ok: bool,
    /// The playlists sent.
    pub sent: usize,
    /// What the peer matched, and the names it did not.
    pub matched: usize,
    pub unmatched: Vec<String>,
    /// Why it failed (never a key).
    pub error: Option<String>,
    /// The peer answered 503: its transfers are paused or its background
    /// hold runs; the next push waits its `Retry-After`.
    pub paused: bool,
}

/// `/api/v1/status.audio_fx_profile`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FxProfileStatus {
    /// The set this node plays.
    pub active: FxProfile,
    /// When PP's set last came (`None`: never).
    pub pp_received_at_ms: Option<i64>,
    pub pp_from_node: Option<String>,
    /// #389 review: PP's global presentation gain its last push carried (the
    /// presentations that take PP's copy play with it).
    pub pp_presentation_gain_db: Option<f64>,
    /// This node's playlists that have PP's copy.
    pub pp_copies: usize,
    /// The pushed names that matched none of this node's playlists.
    pub pp_unmatched: Vec<String>,
    /// This node's playlists with no PP copy (they keep their own set in `pp`).
    pub without_pp_copy: Vec<String>,
    /// The server's clock at the answer (Nastavenia reads "how long ago").
    pub now_ms: i64,
    /// The last push this node sent to its peer `snv` (PP only).
    pub push: Option<FxPushStatus>,
}

/// Nastavenia's line on PP's set: when it came and what it carries.
pub fn received_sk(status: &FxProfileStatus) -> String {
    let Some(at) = status.pp_received_at_ms else {
        return "Nastavenie z PP ešte neprišlo.".to_string();
    };
    let ago = crate::audio_faults::duration_sk((status.now_ms - at).max(0));
    let node = status.pp_from_node.as_deref().unwrap_or("?");
    let mut text = format!(
        "Nastavenie z PP prišlo pred {ago} (uzol {node}, playlistov: {}).",
        status.pp_copies
    );
    if let Some(gain) = status.pp_presentation_gain_db.filter(|g| *g != 0.0) {
        text.push_str(&format!(
            " Hlasitosť prezentácií z PP: {} (platí pri nastavení z PP).",
            crate::audio_fx_view::gain_label(gain)
        ));
    }
    if !status.pp_unmatched.is_empty() {
        text.push_str(&format!(
            " Nespárované z PP: {}.",
            status.pp_unmatched.join(", ")
        ));
    }
    text
}

/// Nastavenia's line on this node's playlists that PP did not send (empty
/// when there is none).
pub fn missing_sk(status: &FxProfileStatus) -> String {
    if status.without_pp_copy.is_empty() {
        return String::new();
    }
    format!(
        "Bez nastavenia z PP (hrajú nastavenie SNV): {}.",
        status.without_pp_copy.join(", ")
    )
}

/// Nastavenia's line on the last push this node SENT (PP): empty when it
/// sent none.
pub fn push_sk(status: &FxProfileStatus) -> String {
    let Some(p) = &status.push else {
        return String::new();
    };
    let ago = crate::audio_faults::duration_sk((status.now_ms - p.at_ms).max(0));
    if !p.ok {
        let why = p.error.as_deref().unwrap_or("neznáma chyba");
        return format!("Odoslanie do {} zlyhalo pred {ago}: {why}.", p.peer);
    }
    let mut text = format!(
        "Odoslané do {} pred {ago}: spárovaných {} z {}.",
        p.peer, p.matched, p.sent
    );
    if !p.unmatched.is_empty() {
        text.push_str(&format!(" Nespárované: {}.", p.unmatched.join(", ")));
    }
    text
}

#[cfg(test)]
#[path = "audio_fx_profile_tests.rs"]
mod tests;
