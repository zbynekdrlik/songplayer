//! #360: the `share-decode` thread — the share's access units through an
//! H.264 decoder (Media Foundation's MFT on Windows, `sp_decoder::h264`), a
//! new decoder per session, just ahead of their place
//! (`video::MAX_DECODED`). A refused unit is counted (`decode_errors`) and
//! the next one is tried; the next key unit (the sharer sends one when it
//! reads the refusal) gets a new decoder, for the old one may be the fault. A
//! session whose decoder cannot be made shows no picture (one WARN), its
//! sound plays on.

use std::time::Duration;

use sp_core::fit::Place;
use sp_core::screen_share::MAX_VIDEO_SIDE;
use sp_decoder::h264::{DecodedPicture, H264Decoder};
use tracing::{info, warn};

use super::ShareShared;
use super::video::Picture;
use crate::playback::frame_buf::SharedFrame;

/// Makes a decoder for a new session.
pub type MakeDecoder = dyn Fn() -> Result<Box<dyn H264Decoder>, String> + Send + Sync;

/// How long one wait for a unit lasts (the stop flag is checked between).
pub const UNIT_WAIT: Duration = Duration::from_millis(100);

/// A decode error is logged at most once per this many.
pub const ERROR_LOG_EVERY: u64 = 100;

/// Whether error number `n` (from 1) is logged.
pub fn is_logged(n: u64) -> bool {
    n % ERROR_LOG_EVERY == 1
}

/// The decode thread's state across units.
pub struct Decode<'a> {
    shared: &'a ShareShared,
    make: &'a MakeDecoder,
    decoder: Option<(u64, Box<dyn H264Decoder>)>,
    /// The session whose decoder could not be made.
    failed: Option<u64>,
    /// The decoder refused a unit since it was made.
    refused: bool,
}

impl<'a> Decode<'a> {
    pub fn new(shared: &'a ShareShared, make: &'a MakeDecoder) -> Self {
        Self {
            shared,
            make,
            decoder: None,
            failed: None,
            refused: false,
        }
    }

    /// Wait for one unit (at most `wait`) and decode it. `false` when none
    /// came.
    pub fn step(&mut self, wait: Duration) -> bool {
        let Some((generation, au)) = self.shared.wait_for_unit(wait) else {
            return false;
        };
        if self.failed == Some(generation) {
            return true;
        }
        let have = self.decoder.as_ref().is_some_and(|(g, _)| *g == generation);
        if !have || (self.refused && au.key) {
            self.refused = false;
            match (self.make)() {
                Ok(d) => {
                    info!(generation, again = have, "screen share: decoder made");
                    self.decoder = Some((generation, d));
                }
                // The old one may still do.
                Err(e) if have => warn!(generation, %e, "screen share: no new H.264 decoder"),
                Err(e) => {
                    warn!(generation, %e, "screen share: no H.264 decoder — no picture this session");
                    self.failed = Some(generation);
                    self.decoder = None;
                    self.shared.decode_figures().decode_errors += 1;
                    return true;
                }
            }
        }
        let Some((_, decoder)) = self.decoder.as_mut() else {
            return true;
        };
        let decoded = decoder.decode(&au.data, au.ts_us * 10);
        let ok = decoded.is_ok();
        self.shared.video().note_decoded(generation, au.key, ok);
        match decoded {
            Ok(pictures) => {
                for p in pictures {
                    self.take(generation, p);
                }
            }
            Err(e) => {
                self.refused = true;
                let n = {
                    let mut f = self.shared.decode_figures();
                    f.decode_errors += 1;
                    f.decode_errors
                };
                if is_logged(n) {
                    warn!(errors = n, key = au.key, %e, "screen share: the decoder refused a unit");
                }
            }
        }
        true
    }
}

impl Decode<'_> {
    /// One decoded picture of session `generation` into its queue; a size
    /// the hello would be refused for is refused here too (the hello's size
    /// binds no stream). A shared screen is always shown whole ([`Place::Fit`]):
    /// the wall's own rule fills the width and cut a phone held upright.
    fn take(&self, generation: u64, p: DecodedPicture) {
        if p.width.max(p.height) > MAX_VIDEO_SIDE {
            self.shared.decode_figures().decode_errors += 1;
            return;
        }
        let size = (p.width, p.height);
        let picture = Picture {
            ts_us: p.ts_100ns / 10,
            width: p.width,
            height: p.height,
            nv12: SharedFrame::placed(p.nv12, Place::Fit),
        };
        if self.shared.video().push_picture(generation, picture) {
            let mut f = self.shared.decode_figures();
            f.pictures += 1;
            f.video_size = Some(size);
        }
    }
}

/// The thread body: decode until the shared stop flag is set.
pub fn run_decode_loop(shared: &ShareShared, make: &MakeDecoder) {
    let mut decode = Decode::new(shared, make);
    while !shared.is_stopped() {
        decode.step(UNIT_WAIT);
    }
    info!("screen share: decode thread stopped");
}

#[cfg(test)]
#[path = "decode_tests.rs"]
pub(crate) mod tests;
