//! Aspect-kept placement of one NV12 picture inside another (pure): the #178
//! preview letterbox (`preview_stream::letterbox_nv12_into`, nearest-neighbour
//! into its fixed 640×360 canvas, on the decode thread, per watched frame —
//! cheap on purpose, `preview.md` iron rule 2).
//!
//! #223 S1a: the rule itself lives in `sp_core::fit`, so the program's GPU
//! compositor (`sp-gpu`) places a picture by the same arithmetic: one
//! placement for every surface keeps a picture where the owner expects it
//! ("one app, one behaviour").

pub use sp_core::fit::{Placement, aspect_fit};
