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
