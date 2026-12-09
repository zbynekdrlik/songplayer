//! #248 Texty's table rules.

use super::*;

#[test]
fn a_row_without_lyrics_is_missing_even_with_a_stale_reference_flag() {
    assert_eq!(LyricsState::of(false, true), LyricsState::Missing);
    assert_eq!(LyricsState::of(false, false), LyricsState::Missing);
    assert_eq!(LyricsState::of(true, true), LyricsState::Star);
    assert_eq!(LyricsState::of(true, false), LyricsState::Base);
}

#[test]
fn each_filter_admits_exactly_its_state_and_all_admits_every_state() {
    let states = [LyricsState::Star, LyricsState::Base, LyricsState::Missing];
    for s in states {
        assert!(LyricsFilter::All.admits(s));
    }
    assert_eq!(
        states.map(|s| LyricsFilter::Star.admits(s)),
        [true, false, false]
    );
    assert_eq!(
        states.map(|s| LyricsFilter::Base.admits(s)),
        [false, true, false]
    );
    assert_eq!(
        states.map(|s| LyricsFilter::Missing.admits(s)),
        [false, false, true]
    );
}

#[test]
fn labels_and_keys_are_distinct_and_slovak() {
    let labels: Vec<_> = LyricsFilter::ALL.iter().map(|f| f.label()).collect();
    assert_eq!(labels, ["Všetky", "★ overené", "základné", "chýba"]);
    let keys: Vec<_> = LyricsFilter::ALL.iter().map(|f| f.key()).collect();
    assert_eq!(keys, ["all", "star", "base", "missing"]);
    assert_eq!(LyricsFilter::default(), LyricsFilter::All);
}

#[test]
fn counts_put_a_star_row_in_with_text_too() {
    let c = counts([
        LyricsState::Star,
        LyricsState::Base,
        LyricsState::Base,
        LyricsState::Missing,
    ]);
    assert_eq!(
        c,
        LyricsCounts {
            with_text: 3,
            star: 1,
            missing: 1
        }
    );
    assert_eq!(counts([]), LyricsCounts::default());
}
