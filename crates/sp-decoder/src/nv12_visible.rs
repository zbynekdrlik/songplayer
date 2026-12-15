//! #388 review item 3: the visible picture of a software-decoded NV12
//! buffer (pure, Linux-tested, in the mutation gate; the Media Foundation
//! glue that copies it is `video/mf_reader.rs`, Windows only).
//!
//! A decoder pads its output to whole macroblocks: Media Foundation's
//! software H.264 decoder turns its current type to the padded size at the
//! first picture (CI run 39081688670: a 160×120 stream reads 160×128, with
//! the native picture as its `MF_MT_MINIMUM_DISPLAY_APERTURE`). Since #388
//! a presentation photo keeps its own aspect at import, so its width is
//! often no multiple of 16 (3001×4003 → 810×1080, 816×1088 coded): the
//! software reader handed the padding over as picture (a strip the photo
//! does not have, its aspect off). The reader now hands over the VISIBLE
//! picture: the aperture at the origin, else the native size
//! (`hw_decode::visible_size`, the D3D path's own rule). Its luma rows are
//! the buffer's first ones; its chroma rows start after ALL the decoded
//! luma rows (`stride × decoded height`), so they are copied from there,
//! never read at `stride × visible height` (a sheared, green picture).

use crate::hw_decode::{VideoArea, visible_size};

/// The visible picture's place in a software decoder's NV12 buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VisibleCopy {
    /// The visible picture's size.
    pub width: u32,
    pub height: u32,
    /// Its luma rows: the buffer's first `luma` bytes.
    pub luma: usize,
    /// Its chroma rows: `chroma_len` bytes from `chroma_at`.
    pub chroma_at: usize,
    pub chroma_len: usize,
}

impl VisibleCopy {
    /// The bytes the copy holds: its luma, then its chroma rows.
    pub fn len(&self) -> usize {
        self.luma + self.chroma_len
    }

    /// Whether it holds no byte.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Where the visible picture lies in a `len`-byte NV12 buffer of the
/// `decoded` size (the current type's) and `stride`: its size is the
/// `aperture` when it is at the origin and inside the decoded size, else
/// [`visible_size`] of the `reference` (the native picture). `None` when
/// the visible picture IS the decoded one, or the buffer does not hold
/// the decoded layout's chroma rows it needs (then it is handed over as it
/// is, as before).
pub fn visible_copy(
    decoded: (u32, u32),
    aperture: Option<VideoArea>,
    reference: Option<(u32, u32)>,
    stride: u32,
    len: usize,
) -> Option<VisibleCopy> {
    let shown = aperture
        .filter(|area| area.x == 0 && area.y == 0)
        .and_then(|area| {
            Some((
                u32::try_from(area.width).ok()?,
                u32::try_from(area.height).ok()?,
            ))
        });
    let (width, height) = visible_size(decoded, shown.or(reference));
    if (width, height) == decoded {
        return None;
    }
    let stride = stride as usize;
    let luma = stride * height as usize;
    let chroma_at = stride * decoded.1 as usize;
    let chroma_len = stride * height.div_ceil(2) as usize;
    (chroma_at + chroma_len <= len).then_some(VisibleCopy {
        width,
        height,
        luma,
        chroma_at,
        chroma_len,
    })
}

#[cfg(test)]
#[path = "nv12_visible_tests.rs"]
mod tests;
