//! #415: records NDI `SP-program` for the post-deploy A/V gate
//! (`e2e/post-deploy-av-sync.spec.ts`), without OBS.
//!
//! SongPlayer stamps the picture and the sound of one program boundary with
//! the same fleet time. The recorder places both on one axis by those stamps
//! alone, so no receiver buffer can move one against the other, and counts
//! every stamp that is missing, doubled, out of order or off the grid.
//! `scripts/av_sync_check.py` then compares the file with the originals.
//!
//! - [`picture`]: the downscale of a received picture.
//! - [`take`]: the placement by stamps and the counts.
//! - [`mkv`]: the file.
//! - [`net`]: the proof that NDI stays off the Dante network.
//! - [`args`], [`report`]: the command line and the JSON verdict.
//! - [`live`]: the run on the real NDI runtime.

pub mod args;
pub mod live;
pub mod mkv;
pub mod net;
pub mod picture;
pub mod report;
pub mod take;
