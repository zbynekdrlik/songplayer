//! #378: the slideshow's settings and its order.

use super::{
    Edit, MAX_SLIDE_FADE_MS, MAX_SLIDE_MS, MIN_SLIDE_MS, NO_SECONDS_SK, Slideshow, SlideshowError,
    next_item,
};

fn show(slide_ms: u64, fade_ms: u64) -> Slideshow {
    Slideshow {
        on: true,
        slide_ms,
        fade_ms,
        looped: true,
    }
}

#[test]
fn the_default_is_off_with_the_owners_times() {
    let d = Slideshow::default();
    assert_eq!(
        (d.on, d.slide_ms, d.fade_ms, d.looped),
        (false, 5_000, 1_000, false)
    );
    assert_eq!(d.checked(), Ok(d));
}

#[test]
fn a_photo_stands_one_second_to_one_hour() {
    assert_eq!((MIN_SLIDE_MS, MAX_SLIDE_MS), (1_000, 3_600_000));
    for ms in [1_000, 3_600_000] {
        assert!(show(ms, 0).checked().is_ok(), "{ms}");
    }
    for ms in [0, 999, 3_600_001] {
        assert_eq!(
            show(ms, 0).checked(),
            Err(SlideshowError::SlideTime),
            "{ms}"
        );
    }
}

#[test]
fn the_crossfade_is_at_most_five_seconds_and_shorter_than_a_photo() {
    assert_eq!(MAX_SLIDE_FADE_MS, 5_000);
    assert!(show(10_000, 5_000).checked().is_ok());
    assert!(show(2_000, 1_999).checked().is_ok());
    assert!(show(2_000, 0).checked().is_ok(), "a cut");
    assert_eq!(show(10_000, 5_001).checked(), Err(SlideshowError::FadeTime));
    assert_eq!(show(2_000, 2_000).checked(), Err(SlideshowError::FadeTime));
}

#[test]
fn the_refusals_have_their_texts() {
    assert_eq!(
        SlideshowError::SlideTime.text(),
        "a photo stands 1 s to 1 h"
    );
    assert_eq!(
        SlideshowError::SlideTime.text_sk(),
        "Čas na fotku je 1 s až 1 h."
    );
    assert!(SlideshowError::FadeTime.text().starts_with("the crossfade"));
    assert!(SlideshowError::FadeTime.text_sk().starts_with("Prelínanie"));
}

#[test]
fn off_a_photo_stands_until_the_tap_and_a_tap_still_crossfades() {
    // #392: the presentation's crossfade is its transition for every
    // switch, a hand tap too ("no hard cut where a fade is set"); auto
    // advance only decides who switches. 0 = a cut.
    let off = Slideshow {
        on: false,
        ..show(5_000, 1_000)
    };
    assert_eq!(
        (off.photo_ms(7_200_000), off.crossfade_ms()),
        (7_200_000, 1_000)
    );
    let cut = Slideshow {
        on: false,
        ..show(5_000, 0)
    };
    assert_eq!(cut.crossfade_ms(), 0);
    let on = show(5_000, 1_000);
    assert_eq!((on.photo_ms(7_200_000), on.crossfade_ms()), (5_000, 1_000));
}

#[test]
fn the_next_item_follows_the_order_and_wraps_only_in_a_loop() {
    let items = [7, 3, 9];
    assert_eq!(next_item(&items, 7, false), Some(3));
    assert_eq!(next_item(&items, 3, false), Some(9));
    assert_eq!(next_item(&items, 9, false), None, "the last stops");
    assert_eq!(next_item(&items, 9, true), Some(7), "round and round");
    assert_eq!(next_item(&items, 5, true), None, "gone from the set");
    assert_eq!(next_item(&[4], 4, true), Some(4), "one photo again");
    assert_eq!(next_item(&[], 4, true), None);
}

#[test]
fn the_api_body_names_loop() {
    let s: Slideshow =
        serde_json::from_str(r#"{"on":true,"slide_ms":3000,"fade_ms":500,"loop":true}"#).unwrap();
    assert_eq!(s, show(3_000, 500));
    assert_eq!(
        serde_json::to_value(s).unwrap()["loop"],
        serde_json::json!(true)
    );
    assert!(serde_json::from_str::<Slideshow>(r#"{"on":true}"#).is_err());
}

#[test]
fn the_row_s_edits_are_checked_before_they_are_stored() {
    let d = Slideshow::default();
    let on = d.edited(Edit::On(true)).unwrap();
    assert_eq!(on, Slideshow { on: true, ..d });
    assert_eq!(on.edited(Edit::On(false)), Ok(d));
    assert_eq!(
        d.edited(Edit::Loop(true)),
        Ok(Slideshow { looped: true, ..d })
    );
    assert_eq!(d.edited(Edit::Slide("3")).map(|s| s.slide_ms), Ok(3_000));
    assert_eq!(
        d.edited(Edit::Slide(" 2,5 ")).map(|s| s.slide_ms),
        Ok(2_500)
    );
    assert_eq!(
        d.edited(Edit::Slide("1:30")).map(|s| s.slide_ms),
        Ok(90_000)
    );
    assert_eq!(d.edited(Edit::Fade("0,5")).map(|s| s.fade_ms), Ok(500));
    assert_eq!(d.edited(Edit::Fade("0")).map(|s| s.fade_ms), Ok(0), "a cut");
    assert_eq!(d.edited(Edit::Slide("päť")), Err(NO_SECONDS_SK));
    assert_eq!(d.edited(Edit::Fade("")), Err(NO_SECONDS_SK));
    assert_eq!(
        d.edited(Edit::Slide("0,5")),
        Err(SlideshowError::SlideTime.text_sk())
    );
    // 1 s a photo with the default 1 s fade: the fade must be shorter.
    assert_eq!(
        d.edited(Edit::Slide("1")),
        Err(SlideshowError::FadeTime.text_sk())
    );
    assert_eq!(
        d.edited(Edit::Fade("6")),
        Err(SlideshowError::FadeTime.text_sk())
    );
}

/// #392 gap 2: the item's own transition as the page shows, explains and
/// reads it.
#[test]
fn an_items_own_transition_reads_and_shows_in_slovak() {
    use super::{item_transition_placeholder, item_transition_shown, item_transition_typed};
    assert_eq!(item_transition_shown(None), "");
    assert_eq!(item_transition_shown(Some(0)), "0");
    assert_eq!(item_transition_shown(Some(1_500)), "1,5");
    assert_eq!(item_transition_placeholder(0), "podľa prezentácie (strih)");
    assert_eq!(
        item_transition_placeholder(1_000),
        "podľa prezentácie (1 s)"
    );
    assert_eq!(
        item_transition_placeholder(500),
        "podľa prezentácie (0,5 s)"
    );
    assert_eq!(item_transition_typed(""), Ok(None));
    assert_eq!(item_transition_typed("  "), Ok(None));
    assert_eq!(item_transition_typed("0"), Ok(Some(0)));
    assert_eq!(item_transition_typed("1,5"), Ok(Some(1_500)));
    assert_eq!(item_transition_typed("1.5"), Ok(Some(1_500)));
    assert_eq!(item_transition_typed("5"), Ok(Some(MAX_SLIDE_FADE_MS)));
    assert_eq!(
        item_transition_typed("5,1"),
        Err("Prechod je najviac 5 sekúnd.")
    );
    assert_eq!(item_transition_typed("x"), Err(NO_SECONDS_SK));
}

/// #392 gap 2 review: an item's own transition, else the presentation's;
/// a photo's stays under its time while the slideshow runs, and only then.
#[test]
fn an_items_crossfade_is_its_own_and_a_photos_stays_under_its_time() {
    let show = |on| Slideshow {
        on,
        slide_ms: 2_000,
        fade_ms: 500,
        looped: false,
    };
    let on = show(true);
    assert_eq!(on.item_crossfade_ms(None, true), 500, "the presentation's");
    assert_eq!(on.item_crossfade_ms(Some(0), true), 0, "a cut");
    assert_eq!(on.item_crossfade_ms(Some(1_999), true), 1_999);
    assert_eq!(on.item_crossfade_ms(Some(2_000), true), 1_999);
    assert_eq!(on.item_crossfade_ms(Some(5_000), true), 1_999);
    assert_eq!(on.item_crossfade_ms(Some(5_000), false), 5_000, "a video");
    let off = show(false);
    assert_eq!(off.item_crossfade_ms(Some(5_000), true), 5_000, "stands");
    assert_eq!(off.item_crossfade_ms(None, true), 500);
}
