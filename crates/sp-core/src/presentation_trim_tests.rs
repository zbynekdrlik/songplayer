use super::*;

fn t(start_ms: Option<u64>, end_ms: Option<u64>) -> Trim {
    Trim { start_ms, end_ms }
}

#[test]
fn points_inside_the_length_are_kept_and_the_files_own_ends_are_none() {
    for (asked, stored) in [
        (t(None, None), t(None, None)),
        (t(Some(5_000), None), t(Some(5_000), None)),
        (t(None, Some(50_000)), t(None, Some(50_000))),
        (t(Some(5_000), Some(50_000)), t(Some(5_000), Some(50_000))),
        (t(Some(0), Some(60_000)), t(None, None)),
        (t(Some(1), Some(59_999)), t(Some(1), Some(59_999))),
        (t(Some(59_999), None), t(Some(59_999), None)),
    ] {
        assert_eq!(asked.checked(Some(60_000)), Ok(stored), "{asked:?}");
    }
}

#[test]
fn points_outside_the_length_or_out_of_order_are_refused() {
    for (asked, why) in [
        (t(None, Some(60_001)), TrimError::Outside),
        (t(Some(60_000), None), TrimError::Outside),
        (t(Some(70_000), Some(10_000)), TrimError::Outside),
        (t(Some(10_000), Some(10_000)), TrimError::Order),
        (t(Some(10_001), Some(10_000)), TrimError::Order),
        (t(None, Some(0)), TrimError::Order),
    ] {
        assert_eq!(asked.checked(Some(60_000)), Err(why), "{asked:?}");
    }
    for unknown in [None, Some(0)] {
        for one in [t(Some(1), None), t(None, Some(1))] {
            assert_eq!(one.checked(unknown), Err(TrimError::NoLength));
        }
        assert_eq!(
            t(None, None).checked(unknown),
            Ok(t(None, None)),
            "points can always be cleared"
        );
    }
}

#[test]
fn each_refusal_says_its_own_reason() {
    let all = [TrimError::NoLength, TrimError::Outside, TrimError::Order];
    assert_eq!(
        all.map(TrimError::text),
        [
            "the item's length is not known yet",
            "a point lies outside the item",
            "the start must be before the end"
        ]
    );
    assert_eq!(
        all.map(TrimError::text_sk),
        [
            "Dĺžka položky ešte nie je známa.",
            "Čas je mimo dĺžky položky.",
            "Začiatok musí byť pred koncom."
        ]
    );
}

#[test]
fn the_end_ends_a_play_from_before_it_only() {
    let trim = t(Some(5_000), Some(50_000));
    assert_eq!(trim.end_from(0), Some(50_000), "from before the start too");
    assert_eq!(trim.end_from(49_999), Some(50_000));
    assert_eq!(trim.end_from(50_000), None, "from the end on: the file's");
    assert_eq!(t(Some(5_000), None).end_from(0), None);
    assert_eq!(trim.ends_at(49_999, 60_000), 50_000);
    assert_eq!(trim.ends_at(50_000, 60_000), 60_000);
    assert_eq!(trim.ends_at(0, 40_000), 40_000, "a file shorter than it");
}

#[test]
fn the_played_length_is_between_the_points() {
    assert_eq!(t(None, None).played_ms(60_000), 60_000);
    assert_eq!(t(Some(5_000), None).played_ms(60_000), 55_000);
    assert_eq!(t(Some(5_000), Some(50_000)).played_ms(60_000), 45_000);
    assert_eq!(t(None, Some(50_000)).played_ms(40_000), 40_000);
}

#[test]
fn a_time_is_typed_as_seconds_minutes_or_hours_with_a_tenth() {
    for (text, ms) in [
        ("0", 0),
        ("75", 75_000),
        ("1:02", 62_000),
        (" 1:02,5 ", 62_500),
        ("1:02.5", 62_500),
        ("61:01", 3_661_000),
        ("1:01:01", 3_661_000),
        ("0:59,9", 59_900),
        ("12345", 12_345_000),
    ] {
        assert_eq!(parse_point(text), Some(ms), "{text}");
    }
    for text in [
        "", ":", "1:", ":5", "1:60", "1:60:00", "1:1:1:1", "x", "-1", "+1", "1,", "1,25", "1,x",
        "123456", "1:02,5,5",
    ] {
        assert_eq!(parse_point(text), None, "{text:?}");
    }
}

#[test]
fn a_point_is_shown_as_it_is_typed() {
    for (ms, text) in [
        (0, "0:00"),
        (62_000, "1:02"),
        (62_099, "1:02"),
        (62_537, "1:02,5"),
    ] {
        assert_eq!(format_point(ms), text);
    }
    assert_eq!(parse_point(&format_point(62_500)), Some(62_500));
}

#[test]
fn a_trimmed_tile_says_so_and_shows_the_length_that_plays() {
    let trim = t(Some(5_000), Some(50_500));
    assert_eq!(tile_length(trim, 65_000), "✂ 0:45");
    assert_eq!(tile_length(t(None, None), 65_000), "1:05");
    assert_eq!(tile_length(t(None, None), 0), "");
    assert_eq!(tile_points(t(None, None), 65_000), None);
    for (trim, text) in [
        (trim, "hrá 0:05 – 0:50,5 z 1:05"),
        (t(Some(5_000), None), "hrá 0:05 – 1:05 z 1:05"),
        (t(None, Some(6_000)), "hrá 0:00 – 0:06 z 1:05"),
    ] {
        assert_eq!(tile_points(trim, 65_000).as_deref(), Some(text));
    }
}

#[test]
fn the_body_takes_only_its_two_fields() {
    let trim: Trim = serde_json::from_str(r#"{"start_ms":5,"end_ms":null}"#).unwrap();
    assert_eq!(trim, t(Some(5), None));
    assert!(serde_json::from_str::<Trim>(r#"{"start":5}"#).is_err());
}

fn gain(trim: Trim, fade_ms: u64, at: f64, from: u64) -> f32 {
    Part {
        trim,
        fade_ms,
        still: false,
        item: None,
        xfade_ms: 0,
        hold_end: false,
        place: crate::fit::Place::Target,
    }
    .gain(at, from, 60_000)
}

#[test]
fn a_fade_goes_up_from_the_start_point_and_down_to_the_end() {
    let trim = t(Some(10_000), Some(20_000));
    for (at, want) in [
        (9_000.0, 0.0),
        (10_000.0, 0.0),
        (10_250.0, 0.25),
        (11_000.0, 1.0),
        (15_000.0, 1.0),
        (19_000.0, 1.0),
        (19_500.0, 0.5),
        (20_000.0, 0.0),
        (21_000.0, 0.0),
    ] {
        assert_eq!(gain(trim, 1_000, at, 10_000), want, "{at}");
        // The position alone counts, wherever the play began.
        assert_eq!(gain(trim, 1_000, at, 15_000), want, "{at} resumed");
    }
    assert_eq!(gain(trim, 0, 10_000.0, 10_000), 1.0, "no fade");
    assert_eq!(gain(t(None, None), 500, 250.0, 0), 0.5);
    assert_eq!(gain(t(None, None), 500, 59_750.0, 0), 0.5, "the file's end");
}

#[test]
fn a_play_from_outside_the_points_fades_where_it_really_ends() {
    let trim = t(Some(10_000), Some(20_000));
    // From before the start point: no dip at it, the same fade-out.
    for at in [5_000.0, 10_000.0, 10_500.0] {
        assert_eq!(gain(trim, 1_000, at, 9_999), 1.0, "{at}");
    }
    assert_eq!(gain(trim, 1_000, 19_500.0, 9_999), 0.5);
    // From the end point on: the file's end.
    assert_eq!(gain(trim, 1_000, 20_000.0, 20_000), 1.0);
    assert_eq!(gain(trim, 1_000, 59_500.0, 20_000), 0.5);
}

#[test]
fn a_range_shorter_than_both_fades_gives_each_half_of_it() {
    let trim = t(Some(10_000), Some(11_000));
    for (at, want) in [(10_250.0, 0.5), (10_500.0, 1.0), (10_750.0, 0.5)] {
        assert_eq!(gain(trim, 1_000, at, 10_000), want, "{at}");
    }
    let past_the_file = t(Some(70_000), None);
    assert_eq!(gain(past_the_file, 1_000, 70_000.0, 70_000), 1.0);
}

#[test]
fn a_fade_is_shown_in_seconds() {
    for (ms, text) in [(0, "0"), (500, "0,5"), (1_000, "1"), (2_530, "2,5")] {
        assert_eq!(format_seconds(ms), text);
    }
}

fn switch_into(item: Option<i64>, xfade_ms: u64) -> Part {
    Part {
        item,
        xfade_ms,
        ..Part::default()
    }
}

#[test]
fn a_switch_into_a_presentation_item_keeps_the_picture_before_it_up() {
    // #391: a hand tap on another photo (the slideshow off: no fade) holds
    // the old photo until the new one's first picture, never the black.
    assert!(switch_into(Some(7), 0).bridges_a_switch());
    // The slideshow's crossfade, as before.
    assert!(switch_into(Some(7), 1_000).bridges_a_switch());
    // A fade asked with no item named still bridges (nothing but the
    // slideshow asks one).
    assert!(switch_into(None, 1_000).bridges_a_switch());
    // A song's change keeps the pre-roll's black.
    assert!(!switch_into(None, 0).bridges_a_switch());
}

/// #392 gap 5 review: a held end keeps its picture whole to the end point
/// while its sound fades out; its picture still fades in. Any other part's
/// picture fades exactly as its sound.
#[test]
fn a_held_end_fades_its_sound_out_but_never_its_picture() {
    let trim = Trim {
        start_ms: Some(2_000),
        end_ms: Some(5_000),
    };
    let part = |hold_end| Part {
        trim,
        fade_ms: 1_000,
        hold_end,
        ..Part::default()
    };
    let held = part(true);
    for (at, picture, sound) in [
        (2_000.0, 0.0, 0.0),
        (2_500.0, 0.5, 0.5),
        (4_000.0, 1.0, 1.0),
        (4_500.0, 1.0, 0.5),
        (5_000.0, 1.0, 0.0),
    ] {
        assert_eq!(held.picture_gain(at, 2_000, 60_000), picture, "{at}");
        assert_eq!(held.gain(at, 2_000, 60_000), sound, "{at}");
    }
    assert_eq!(
        held.picture_gain(4_500.0, 0, 60_000),
        1.0,
        "a seek from before"
    );
    let plain = part(false);
    for at in [2_000.0, 2_500.0, 4_500.0, 5_000.0] {
        assert_eq!(
            plain.picture_gain(at, 2_000, 60_000),
            plain.gain(at, 2_000, 60_000),
            "{at}"
        );
    }
}

/// #392 gap 3: an item's mode by its stored / sent name, both ways, and the
/// row's option for each; a song's `Target` is no item's and reads `fit`,
/// any other name is refused.
#[test]
fn an_item_s_mode_is_named_fit_fill_or_stretch() {
    assert_eq!(ITEM_PLACES, [Place::Fit, Place::Fill, Place::Stretch]);
    for (place, name, label) in [
        (Place::Fit, "fit", "Celý obrázok"),
        (Place::Fill, "fill", "Vyplniť (orezať)"),
        (Place::Stretch, "stretch", "Roztiahnuť"),
    ] {
        assert_eq!(place_name(place), name);
        assert_eq!(place_of_name(name), Some(place), "{name}");
        assert_eq!(place_label_sk(place), label);
    }
    assert_eq!(place_name(Place::Target), "fit");
    assert_eq!(place_label_sk(Place::Target), "Celý obrázok");
    for refused in ["", "Fill", "cover", "fit ", "target"] {
        assert_eq!(place_of_name(refused), None, "{refused:?}");
    }
    assert_eq!(Part::default().place, Place::Target, "a song's");
}
