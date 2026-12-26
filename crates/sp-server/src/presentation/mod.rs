//! #362: a presentation — a playlist of kind `presentation` whose items the
//! operator prepared (images, videos, MP3s uploaded from the browser, and
//! YouTube videos), played on program by a click, with pause and seek.
//!
//! Its rows are `videos` of that playlist plus V47 `presentation_items`
//! (the order, the item's kind, its title). They are no songs: no worker
//! but the download takes them ([`not_presentation_item!`] in
//! `db::queue_row!`); a YouTube item is downloaded like any video.

pub mod convert; // the ffmpeg runs into the split video + FLAC layout
pub mod import; // a finished upload becomes an item
pub mod ndi; // #415: the NDI inputs among the items
pub mod pending; // #384: a finished upload waits for its import on disk
pub mod picked; // #430: the files picked in the app window's own dialog
pub mod probe; // what an upload is, from ffmpeg's description of it
pub mod scrub; // #380: the seek bar's pictures, of any video
pub mod slideshow; // #378: the slideshow's settings and its next item
pub mod store; // presentations and their items
pub mod thumb; // an item's thumbnail, one JPEG of its made video
pub mod upload; // an upload in 8 MiB parts (Cloudflare caps a body at 100 MB)
pub mod web_address; // #415: which addresses a web page may have

/// The `playlists.kind` of a presentation.
pub const PRESENTATION_KIND: &str = "presentation";

/// The ONE SQL fragment that keeps a presentation's item out of the song
/// workers' queues (lyrics, stems, dub, the upgrade, metadata). Unqualified
/// like `test_item::not_test_item!`: it reads the innermost `videos` in
/// scope. The download queue does NOT use it — a YouTube item is
/// downloaded like any video.
macro_rules! not_presentation_item {
    () => {
        "playlist_id NOT IN (SELECT id FROM playlists WHERE kind = 'presentation')"
    };
}
pub(crate) use not_presentation_item;

#[cfg(test)]
#[path = "mod_tests.rs"]
mod tests;
