use super::*;

/// Deep review, #362: an item id is reused after the newest item is removed;
/// the cached picture must not follow it.
#[test]
fn a_thumbnail_url_changes_with_the_video_behind_a_reused_item_id() {
    assert_eq!(
        thumb_url(7, 3, 41),
        "/api/v1/presentations/7/items/3/thumb?v=41"
    );
    assert_ne!(thumb_url(7, 3, 41), thumb_url(7, 3, 42));
}

#[test]
fn now_reads_air_plays_paused_or_nothing() {
    assert_eq!(now_of(true, 5, true, false, true), Some((5, Now::Air)));
    assert_eq!(now_of(true, 5, true, false, false), Some((5, Now::Plays)));
    assert_eq!(now_of(true, 5, false, true, false), Some((5, Now::Paused)));
    assert_eq!(now_of(true, 5, false, true, true), Some((5, Now::Paused)));
    assert_eq!(now_of(true, 5, false, false, false), None);
    assert_eq!(now_of(false, 5, true, false, true), None, "unknown");
    assert_eq!(now_of(true, 0, true, false, true), None, "no video");
}

/// Deep review: A, X, C, X — the same file twice is one video row.
const AXCX: [(i64, i64); 4] = [(1, 10), (2, 20), (3, 30), (4, 20)];

#[test]
fn the_current_tile_is_the_one_last_played_when_it_carries_the_video() {
    assert_eq!(current_item(&AXCX, Some(20), Some(4)), Some(4));
    assert_eq!(current_item(&AXCX, Some(20), Some(2)), Some(2));
    assert_eq!(
        current_item(&AXCX, Some(20), None),
        Some(2),
        "the first of the video"
    );
    assert_eq!(
        current_item(&AXCX, Some(20), Some(3)),
        Some(2),
        "the last tap plays no more"
    );
    assert_eq!(current_item(&AXCX, None, Some(4)), None, "nothing plays");
    assert_eq!(current_item(&AXCX, Some(99), None), None);
}

#[test]
fn a_step_moves_from_the_current_tile_and_holds_at_the_ends() {
    assert_eq!(
        step_target(&AXCX, Some(4), false),
        Some((3, 30)),
        "back from the second X"
    );
    assert_eq!(step_target(&AXCX, Some(2), true), Some((3, 30)));
    assert_eq!(
        step_target(&AXCX, Some(3), true),
        Some((4, 20)),
        "on to the second X, never the first"
    );
    assert_eq!(
        step_target(&AXCX, Some(4), true),
        Some((4, 20)),
        "held at the end"
    );
    assert_eq!(
        step_target(&AXCX, Some(1), false),
        Some((1, 10)),
        "held at the start"
    );
    assert_eq!(step_target(&AXCX, None, true), Some((1, 10)));
    assert_eq!(step_target(&AXCX, None, false), Some((1, 10)));
    assert_eq!(step_target(&[], Some(1), true), None);
}

/// #376: one file twice is two tiles of one video.
#[test]
fn a_tile_is_sure_when_it_was_tapped_here_or_is_the_videos_only_one() {
    let items = [(1, 10), (2, 20), (3, 10)];
    assert_eq!(sure_item(&items, Some(20), None), Some(2));
    assert_eq!(sure_item(&items, Some(10), Some(3)), Some(3));
    assert_eq!(sure_item(&items, Some(10), Some(1)), Some(1));
    assert_eq!(sure_item(&items, Some(10), None), None, "which of the two?");
    assert_eq!(sure_item(&items, Some(10), Some(2)), None, "tapped another");
    assert_eq!(sure_item(&items, None, Some(1)), None);
    assert_eq!(sure_item(&items, Some(30), None), None);
}

#[test]
fn each_kind_has_its_words_badge_and_sign() {
    let all = |kind| (kind_sk(kind), kind_badge(kind), kind_sign(kind));
    assert_eq!(all("image"), ("obrázok", "OBRÁZOK", "▣"));
    assert_eq!(all("video"), ("video", "VIDEO", "▶"));
    assert_eq!(all("audio"), ("zvuk", "ZVUK", "♪"));
    assert_eq!(all("youtube"), ("YouTube", "YOUTUBE", "▶"));
    assert_eq!(all("?"), ("", "", "▶"));
}

#[test]
fn a_web_page_stands_without_a_thumbnail_and_says_it_cannot_play_yet() {
    let of = |kind| (stands(kind), has_thumb(kind), not_ready_sk(kind));
    assert_eq!(of("web"), (true, false, "zatiaľ sa nedá prehrať"));
    assert_eq!(of("image"), (true, true, "pripravuje sa"));
    assert_eq!(of("audio"), (false, false, "pripravuje sa"));
    assert_eq!(of("video"), (false, true, "pripravuje sa"));
    assert_eq!(of("youtube"), (false, true, "pripravuje sa"));
    let texts = (kind_sk("web"), kind_badge("web"), kind_sign("web"));
    assert_eq!(texts, ("webová stránka", "WEB", "www"));
    let texts = (kind_sk("ndi"), kind_badge("ndi"), kind_sign("ndi"));
    assert_eq!(texts, ("vstup NDI", "NDI", "ndi"));
    assert!(stands("ndi") && !has_thumb("ndi"));
}
