//! #248 the shared shell (mockup v2, approved 8.12.2026): the program bar's
//! cut groups and the health bar's short names. WASM-safe, tested here
//! (sp-ui has no test job).

use crate::models::Playlist;

/// A playlist of this kind is a presentation (#362; sp-server's
/// `presentation::PRESENTATION_KIND`).
pub const PRESENTATION_KIND: &str = "presentation";

/// The program bar's cut buttons, grouped as the mockup shows them: music
/// (every playlist that is not a presentation: YouTube, set lists, Dabing)
/// and presentations, each by name (case-insensitive). "Ostatné" (the NDI
/// input, Blank) is fixed and not a playlist.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CutGroups {
    pub music: Vec<Playlist>,
    pub presentations: Vec<Playlist>,
}

pub fn cut_groups(playlists: &[Playlist]) -> CutGroups {
    let mut all = playlists.to_vec();
    all.sort_by_key(|a| a.name.to_lowercase());
    let (presentations, music) = all.into_iter().partition(|p| p.kind == PRESENTATION_KIND);
    CutGroups {
        music,
        presentations,
    }
}

/// The health bar's short name for each segment: a segment that is fine
/// shows only its dot and this name (its full text is the tooltip and the
/// Stav page); a segment that is not fine shows its full text.
pub fn short_name(testid: &str) -> &'static str {
    match testid {
        "health-ws" => "Spojenie",
        "health-obs" => "OBS",
        "health-genlock" => "Genlock",
        "health-resolume" => "Resolume",
        "health-wall" => "Stena",
        "health-tools" => "Nástroje",
        "health-lan" => "LAN",
        "health-paid-ai" => "Platené AI",
        _ => "",
    }
}

#[cfg(test)]
#[path = "shell_tests.rs"]
mod tests;
