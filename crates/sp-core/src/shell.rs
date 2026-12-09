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

/// Lower case with the Slovak (and common Latin) diacritics taken off, so a
/// search typed without them finds "Ježiš" as "jezis".
pub fn fold(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'á' | 'ä' | 'à' | 'â' | 'ã' | 'å' => 'a',
            'č' | 'ç' | 'ć' => 'c',
            'ď' => 'd',
            'é' | 'ě' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ľ' | 'ĺ' | 'ł' => 'l',
            'ň' | 'ñ' | 'ń' => 'n',
            'ó' | 'ô' | 'ö' | 'ò' | 'õ' | 'ő' => 'o',
            'ŕ' | 'ř' => 'r',
            'š' | 'ś' => 's',
            'ť' => 't',
            'ú' | 'ů' | 'ü' | 'ù' | 'û' | 'ű' => 'u',
            'ý' | 'ÿ' => 'y',
            'ž' | 'ź' | 'ż' => 'z',
            c => c,
        })
        .collect()
}

/// The Prehľad song column's search (#248): every word of the query (split
/// on whitespace) is found in the song's title or artist, case- and
/// diacritics-insensitive. A blank query matches every song.
pub fn song_matches(query: &str, title: &str, artist: &str) -> bool {
    let hay = fold(&format!("{title} {artist}"));
    fold(query).split_whitespace().all(|w| hay.contains(w))
}

/// #248 Nastavenia's categories (mockup v2), in the left column's order:
/// the key (`/settings#<key>`, the `data-cat` of each block) and its label.
pub const SETTINGS_CATEGORIES: [(&str, &str); 9] = [
    ("program", "Program a prechody"),
    ("outputs", "Zvukové výstupy"),
    ("playlist-audio", "Zvuk playlistov"),
    ("video", "Video a výstupy Spout"),
    ("ai", "Texty a AI"),
    ("dabing", "Dabing"),
    ("inputs", "Vstupy (NDI, Companion)"),
    ("connections", "Pripojenia (OBS, Resolume)"),
    ("system", "Systém a dáta"),
];

/// The category a `/settings` URL hash opens (`#ai`, `ai`); an empty or
/// unknown one opens the first.
pub fn settings_category(hash: &str) -> &'static str {
    let key = hash.trim_start_matches('#');
    SETTINGS_CATEGORIES
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(k, _)| *k)
        .unwrap_or(SETTINGS_CATEGORIES[0].0)
}

#[cfg(test)]
#[path = "shell_tests.rs"]
mod tests;
