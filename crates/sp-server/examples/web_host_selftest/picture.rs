//! Reads a page's newest picture as the program does: NV12, by SongPlayer's
//! own reader.

use sp_server::web_host::feed::Shown;
use sp_server::web_host::picture::{Nv12, ReadPage, Reader};

/// The colour of one pixel of an NV12 picture (BT.709, limited range), red
/// first.
fn of(picture: &Nv12, x: u32, y: u32) -> [u8; 3] {
    let (x, y, width) = (x as usize, y as usize, picture.width as usize);
    let chroma = width * picture.height as usize + y / 2 * width + x / 2 * 2;
    let at = |i: usize, zero: f32, range: f32| (f32::from(picture.bytes[i]) - zero) / range;
    let luma = at(y * width + x, 16.0, 219.0);
    let (cb, cr) = (at(chroma, 128.0, 224.0), at(chroma + 1, 128.0, 224.0));
    [
        luma + 1.5748 * cr,
        luma - 0.1873 * cb - 0.4681 * cr,
        luma + 1.8556 * cb,
    ]
    .map(|c| (c * 255.0).round().clamp(0.0, 255.0) as u8)
}

#[derive(Default)]
pub struct Eye(Reader);

impl Eye {
    pub fn pixel(&mut self, shown: &Shown, x: u32, y: u32) -> Result<[u8; 3], String> {
        let picture = self.0.read(shown).ok_or("the picture could not be read")?;
        Ok(of(&picture, x, y))
    }
}
