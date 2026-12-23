//! A page's newest picture as NV12 (#415): read off the host's shared textures
//! by the reader of the thread that needs it (`playback::page_pictures`, the
//! operator's view). Off Windows there is none.

use super::feed::{Shown, TextureSet};

/// A page's picture: NV12, its rows packed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Nv12 {
    pub width: u32,
    pub height: u32,
    pub bytes: Vec<u8>,
}

impl Nv12 {
    /// How many bytes a picture of `textures` has.
    pub fn bytes_of(textures: &TextureSet) -> usize {
        textures.width as usize * textures.height as usize * 3 / 2
    }
}

pub trait ReadPage {
    /// Read into `picture`, whose buffer is used again. `false`: not this time
    /// (the host holds the texture, or the graphics card failed; the reader
    /// starts anew by itself).
    fn read(&mut self, shown: &Shown, picture: &mut Nv12) -> bool;
}

#[cfg(windows)]
pub use super::picture_win::Reader;
