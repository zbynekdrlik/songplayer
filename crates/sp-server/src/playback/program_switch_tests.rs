//! #221 L2: the pure part of the switch path, the refusal rule. The path
//! itself runs through the real router in `api/program_tests_switch.rs` (a
//! cut) and `api/program_tests_share.rs` (the share).
//! Wired via `#[cfg(test)] #[path = "program_switch_tests.rs"] mod tests;`.

use super::*;
use crate::playback::scene_catalog::SceneCatalog;

/// #221 ROZHODNUTÉ 6022247729: a dashboard cut takes a playlist's catalog
/// scene, or names why it is refused — inactive (not among the active
/// playlists the catalog was built from) or active with no scene (no NDI
/// output name, or one another active playlist shares).
#[test]
fn a_cut_takes_the_catalog_scene_or_names_why_it_is_refused() {
    let catalog = SceneCatalog::new([(7, "SP-fast"), (8, ""), (9, "SP-dup"), (10, "sp-DUP")]);
    assert_eq!(cut_scene(&catalog, 7), Ok("sp-fast"));
    for pid in [8, 9, 10] {
        assert_eq!(cut_scene(&catalog, pid), Err(Refusal::NoScene), "{pid}");
    }
    assert_eq!(cut_scene(&catalog, 3), Err(Refusal::Inactive));
    assert_eq!(
        [Refusal::Inactive.reason(), Refusal::NoScene.reason()],
        [PLAYLIST_INACTIVE, NO_SCENE]
    );
    assert_eq!(
        [PLAYLIST_INACTIVE, NO_SCENE],
        ["playlist_inactive", "no_scene"]
    );
    assert!(Refusal::Inactive.message().contains("inactive"));
    assert!(Refusal::NoScene.message().contains("names no scene"));
}

/// #450: what is held after a switch. The owner's case, in any order: the
/// sound of `ytfast` (7) under the photos.
#[test]
fn a_presentation_keeps_a_held_sound_and_any_other_source_ends_it() {
    let ask = |source, sound| Ask { source, sound };
    use AskSound::{ByRule, Follow, Hold};
    for (ask, held, to_presentation, after) in [
        (ask(Some(1322), ByRule), Some(7), true, Some(7)),
        (ask(Some(1322), ByRule), None, true, None),
        (ask(Some(4), ByRule), Some(7), false, None),
        (ask(None, Hold(7)), None, false, Some(7)),
        (ask(None, Hold(7)), Some(4), false, Some(7)),
        (ask(None, Follow), Some(7), false, None),
        (ask(None, ByRule), Some(7), false, Some(7)),
        (ask(Some(1322), Follow), Some(7), true, None),
        (ask(Some(PROGRAM_BLANK_ID), Hold(7)), None, false, Some(7)),
    ] {
        assert_eq!(held_after(ask, held, to_presentation), after, "{ask:?}");
    }
}
