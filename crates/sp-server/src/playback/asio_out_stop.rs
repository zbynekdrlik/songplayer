//! #289: the end of a stopped ASIO / Dante output (its entry changed, went
//! off, was removed), a child module of `asio_out.rs` (its 1000-line cap).
//!
//! What the card has in its ring plays out, the splice's hold fades out
//! behind it, silence follows until the device has put the fade out; only
//! then the driver closes. All on the worker's thread, through the ring: the
//! driver's callback does nothing new.

use super::feed::ring_frames;
use super::{AsioDevice, Run};
use crate::playback::asio_state::{POLL_100NS, close_reason};
use crate::playback::asrc_servo::{frames_from_100ns, frames_to_100ns};
use crate::playback::vban_out::VbanClock;
use crate::playback::vban_packet::VBAN_CHANNELS;

/// The longest the driver stays open for it, in polls: 1 s. The output built
/// in its place tries the same driver again after 2 s
/// (`asio_state::BACKOFF_S`), and the ASIO host gives its workers 2 s at its
/// exit: more in the ring (a delay over 1 s) is cut.
const MOST_POLLS: i64 = 100;
/// A card that took nothing for two callbacks and this many polls has died.
const DEAD_POLLS: i64 = 5;

/// Play `run` out under a fade (see the module doc). `ticking`: the card takes
/// what the ring holds.
pub(super) fn fade_out(
    run: &mut Run,
    device: &mut dyn AsioDevice,
    clock: &mut dyn VbanClock,
    ticking: bool,
) {
    if !run.primed || !ticking {
        return;
    }
    let buffer = run.opened.buffer_frames as usize;
    // What the card may take until the next look: the ring never runs short.
    let spare = frames_from_100ns(POLL_100NS, run.opened.rate) as usize + buffer;
    // The hold's fade, then silence for as long as the device keeps a frame.
    let silence = run.splice.held_frames() + run.driver_latency_frames as usize + spare;
    run.splice.insert(silence);
    let mut left = run.splice.process(&[]);
    let callbacks = frames_to_100ns(2 * buffer as i64, run.opened.rate);
    let dead_after = callbacks / POLL_100NS + DEAD_POLLS;
    let (mut taken, mut quiet) = (device.consumed_frames(), 0);
    for _ in 0..MOST_POLLS {
        // The ring may have no room for a long device latency at once.
        (_, left) = run.producer.push_partial_slice(left);
        let ring = ring_frames(&run.producer);
        if left.is_empty() && ring <= spare {
            return;
        }
        clock.sleep_100ns(POLL_100NS);
        // It pumps the driver's messages too.
        if close_reason(&device.poll(), run.opened.rate).is_some() {
            return;
        }
        let now = device.consumed_frames();
        quiet = if now == taken { quiet + 1 } else { 0 };
        taken = now;
        if quiet > dead_after {
            return;
        }
    }
    tracing::warn!(
        unplayed_frames = ring_frames(&run.producer) + left.len() / VBAN_CHANNELS,
        "asio output: stopped with more to play than it may hold the driver for - cut"
    );
}
