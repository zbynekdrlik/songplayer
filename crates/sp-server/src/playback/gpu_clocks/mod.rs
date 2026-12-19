//! #317: SongPlayer holds the NVIDIA GPU's clocks fixed while it plays video:
//! the end of a 3840×2160 hardware decode makes the driver set them anew and
//! the whole GPU stands still for 40–190 ms. The pure decisions: which clocks
//! (`choice.rs`) and when (`hold.rs`).

pub mod choice;
pub mod hold;
