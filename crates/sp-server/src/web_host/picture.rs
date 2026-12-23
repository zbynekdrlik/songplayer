//! A page's newest picture as NV12 (#415): read off the host's shared textures
//! by the reader of the thread that needs it (the program's producer, the
//! operator's view). Off Windows there is none.

use super::feed::Shown;

/// A page's picture: NV12, its rows packed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Nv12 {
    pub width: u32,
    pub height: u32,
    pub bytes: Vec<u8>,
}

pub trait ReadPage {
    /// `None`: not this time (the host holds the texture, or the graphics card
    /// failed; the reader starts anew by itself).
    fn read(&mut self, shown: &Shown) -> Option<Nv12>;
}

#[cfg(windows)]
pub use super::picture_win::Reader;
