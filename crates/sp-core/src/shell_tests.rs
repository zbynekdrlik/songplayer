//! #248 the shared shell.

use super::*;

fn pl(id: i64, name: &str, kind: &str) -> Playlist {
    serde_json::from_value(serde_json::json!({
        "id": id, "name": name, "youtube_url": "", "kind": kind
    }))
    .unwrap()
}

#[test]
fn presentations_go_to_their_own_group_and_each_group_is_by_name() {
    let all = [
        pl(1, "ytworship", "youtube"),
        pl(2, "Nedeľa – oznamy", "presentation"),
        pl(3, "Dabing", "dabing"),
        pl(4, "alex set", "custom"),
        pl(5, "Krst 14.12.", "presentation"),
    ];
    let g = cut_groups(&all);
    let ids = |v: &[Playlist]| v.iter().map(|p| p.id).collect::<Vec<_>>();
    assert_eq!(ids(&g.music), [4, 3, 1]);
    assert_eq!(ids(&g.presentations), [5, 2]);
}

#[test]
fn no_playlists_no_groups() {
    assert_eq!(cut_groups(&[]), CutGroups::default());
}

#[test]
fn every_compact_segment_has_a_short_name_and_others_none() {
    for id in [
        "health-ws",
        "health-obs",
        "health-genlock",
        "health-resolume",
        "health-wall",
        "health-tools",
        "health-lan",
        "health-paid-ai",
    ] {
        assert!(!short_name(id).is_empty(), "{id}");
    }
    assert_eq!(short_name("health-ws"), "Spojenie");
    assert_eq!(short_name("health-obs"), "OBS");
    assert_eq!(short_name("health-genlock"), "Genlock");
    assert_eq!(short_name("health-resolume"), "Resolume");
    assert_eq!(short_name("health-wall"), "Stena");
    assert_eq!(short_name("health-tools"), "Nástroje");
    assert_eq!(short_name("health-lan"), "LAN");
    assert_eq!(short_name("health-paid-ai"), "Platené AI");
    assert_eq!(short_name("health-version"), "");
    assert_eq!(short_name("health-environment"), "");
}

#[test]
fn fold_takes_off_case_and_slovak_diacritics() {
    assert_eq!(fold("Ježiš Kristus ŇÔĽ"), "jezis kristus nol");
    assert_eq!(fold("Čierťaď Ľúbý Ŕázô"), "ciertad luby razo");
    assert_eq!(fold("Gloria"), "gloria");
}

#[test]
fn a_song_matches_when_every_query_word_is_in_title_or_artist() {
    assert!(song_matches("", "Gloria", "C. Gayle"));
    assert!(song_matches("   ", "Gloria", "C. Gayle"));
    assert!(song_matches("glo", "Gloria", "C. Gayle"));
    assert!(song_matches("gayle gloria", "Gloria", "C. Gayle"));
    assert!(song_matches("JEZIS", "Ježiš je Pán", ""));
    assert!(song_matches("ježiš", "Jezis je Pan", ""));
    assert!(!song_matches("gloria noel", "Gloria", "C. Gayle"));
    assert!(!song_matches("lift", "Gloria", "C. Gayle"));
}

#[test]
fn a_settings_hash_opens_its_category_and_anything_else_the_first() {
    assert_eq!(settings_category("#ai"), "ai");
    assert_eq!(settings_category("system"), "system");
    assert_eq!(settings_category("#connections"), "connections");
    assert_eq!(settings_category(""), "program");
    assert_eq!(settings_category("#nope"), "program");
    let keys: Vec<_> = SETTINGS_CATEGORIES.iter().map(|(k, _)| *k).collect();
    let mut unique = keys.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), keys.len());
}
