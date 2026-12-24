//! #362: the presentations page's view rules (WASM-safe, tested here; the
//! sp-ui crate has no test job).

/// A tile's thumbnail URL. The item id alone is no cache key: SQLite gives a
/// removed newest item's id to the next one (`presentation_items` has no
/// AUTOINCREMENT), and the picture is cached a day — so the URL carries the
/// video id, which never repeats.
pub fn thumb_url(presentation: i64, item: i64, video_id: i64) -> String {
    format!("/api/v1/presentations/{presentation}/items/{item}/thumb?v={video_id}")
}

/// #415: the kind of an item that is a web page (never stored in
/// `presentation_items.item_kind`, `sp-server`'s `presentation::store`).
pub const WEB: &str = "web";

/// #415: the kind of an item that is a computer sending NDI (never stored
/// there either).
pub const NDI: &str = "ndi";

/// Whether an item of `kind` stands until the next one: no length, no place
/// to seek to, no start, end or fade of its own.
pub fn stands(kind: &str) -> bool {
    matches!(kind, "image" | WEB | NDI)
}

/// Whether an item of `kind` has a thumbnail: a sound's picture is black, a
/// page and an NDI input have no file.
pub fn has_thumb(kind: &str) -> bool {
    !matches!(kind, "audio" | WEB | NDI)
}

/// Why an item that cannot be played now waits.
pub fn not_ready_sk(kind: &str) -> &'static str {
    match kind {
        WEB => "zatiaľ sa nedá prehrať",
        _ => "pripravuje sa",
    }
}

/// An item's kind in words.
pub fn kind_sk(kind: &str) -> &'static str {
    match kind {
        "image" => "obrázok",
        "video" => "video",
        "audio" => "zvuk",
        "youtube" => "YouTube",
        WEB => "webová stránka",
        NDI => "vstup NDI",
        _ => "",
    }
}

/// The badge on its tile.
pub fn kind_badge(kind: &str) -> &'static str {
    match kind {
        "image" => "OBRÁZOK",
        "video" => "VIDEO",
        "audio" => "ZVUK",
        "youtube" => "YOUTUBE",
        WEB => "WEB",
        NDI => "NDI",
        _ => "",
    }
}

/// The sign a tile shows where it has no thumbnail.
pub fn kind_sign(kind: &str) -> &'static str {
    match kind {
        "audio" => "♪",
        "image" => "▣",
        WEB => "www",
        NDI => "ndi",
        _ => "▶",
    }
}

/// What a presentation's pipeline does with its current video.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Now {
    /// Decoding, off program.
    Plays,
    /// Decoding, on program.
    Air,
    /// Paused: its tile keeps its place for ⏮ / ⏭ (and a picture its
    /// "held" line), never a frame.
    Paused,
}

/// [`Now`] from the WS state (`decoding` = transport Playing or state
/// Playing; `paused` = transport Paused). `None` while unknown or idle.
pub fn now_of(
    known: bool,
    video_id: i64,
    decoding: bool,
    paused: bool,
    on_program: bool,
) -> Option<(i64, Now)> {
    if !known || video_id == 0 {
        return None;
    }
    let now = match (decoding, paused) {
        (true, _) if on_program => Now::Air,
        (true, _) => Now::Plays,
        (false, true) => Now::Paused,
        (false, false) => return None,
    };
    Some((video_id, now))
}

/// The tile that plays: the one last tapped / stepped to when it still
/// carries the playing video (one file twice is ONE video row, two items),
/// else the first tile of that video. `items` = (item id, video id) in order.
pub fn current_item(items: &[(i64, i64)], playing: Option<i64>, last: Option<i64>) -> Option<i64> {
    let video = playing?;
    if let Some(last) = last
        && items.iter().any(|&(i, v)| i == last && v == video)
    {
        return Some(last);
    }
    items.iter().find(|&&(_, v)| v == video).map(|&(i, _)| i)
}

/// The tile that plays when that is certain: the one last tapped here, else
/// the only tile of the playing video. With two tiles of it and none tapped
/// here (a tap in another tab, a reload) nobody knows which: `None` (#376:
/// a point must never go to the wrong one).
pub fn sure_item(items: &[(i64, i64)], playing: Option<i64>, last: Option<i64>) -> Option<i64> {
    let item = current_item(items, playing, last)?;
    let tiles = items.iter().filter(|i| Some(i.1) == playing).count();
    (tiles == 1 || last == Some(item)).then_some(item)
}

/// ⏮ / ⏭: the ready tile before / after `current` (the first with none,
/// held at either end). `ready` = (item id, video id) of the ready tiles in
/// order. `None` = nothing to play.
pub fn step_target(
    ready: &[(i64, i64)],
    current: Option<i64>,
    forward: bool,
) -> Option<(i64, i64)> {
    if ready.is_empty() {
        return None;
    }
    let at = current.and_then(|c| ready.iter().position(|&(i, _)| i == c));
    let next = match (at, forward) {
        (None, _) => 0,
        (Some(i), true) => (i + 1).min(ready.len() - 1),
        (Some(i), false) => i.saturating_sub(1),
    };
    Some(ready[next])
}

#[cfg(test)]
#[path = "presentation_view_tests.rs"]
mod tests;
