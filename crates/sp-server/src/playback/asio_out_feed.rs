//! The ASIO / Dante worker's hand-off of a program block to the card's ring
//! (#233), and what it plays when none comes (#289 step 3): a child module
//! of `asio_out.rs` (its 1000-line cap).
//!
//! A block that has not come when the ring is about to fail the card is ONE
//! silence: the splice fades out what is left, silence follows step by step,
//! and the next block fades in behind it. A block that then plays late keeps
//! its lag (the servo's ratio drains it, the owner's ruling 6860359169); one
//! that would play early (a boundary that never came) waits for its instant
//! in the same silence (`Observation::silent`).
//!
//! A block that is not the one right after the last ([`follows`]) is a jump
//! of the program: always under fades, the resampler's window over it muted.
//! When audio is missing there and the servo saw no deficit (a late or
//! delayed output holds more than its floor), it is a fault counted with the
//! hard re-centres (`Recentre::Missing`); nothing is inserted, the hole
//! shortens the lag. Sound after silence, and silence after sound, goes under
//! the same fades on consecutive stamps too (the program's standby, a block
//! that was none): neither is late, both step the sound.

use tracing::warn;

use super::output_margin::HandOffs;
use super::{AsioDevice, AsioOut, HardRecentre, Run};
use crate::playback::asio_state::{
    POLL_100NS, conceal_frames, conceal_wait_100ns, ring_margin_100ns,
};
use crate::playback::asrc_servo::{
    Observation, Recentre, SLOT_100NS, frames_from_100ns, frames_to_100ns,
};
use crate::playback::audio_out_block::ProgramBlock;
use crate::playback::stat_window::WarnLimiter;
use crate::playback::vban_packet::VBAN_CHANNELS;

/// A hard re-centre as the worker keeps it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Hard {
    cause: Recentre,
    recentre_100ns: i64,
    lateness_100ns: i64,
    at_100ns: i64,
}

impl Hard {
    /// As the status shows it, at `now_100ns`.
    pub(super) fn status(&self, now_100ns: i64) -> HardRecentre {
        HardRecentre {
            cause: self.cause.as_str(),
            ms: self.recentre_100ns as f64 / 10_000.0,
            lateness_ms: self.lateness_100ns as f64 / 10_000.0,
            ago_s: (now_100ns - self.at_100ns) as f64 / 1e7,
        }
    }
}

/// At most one hard re-centre WARN, and one late block WARN, per this much
/// of the wall (100 ns).
pub(super) const WARN_EVERY_100NS: i64 = 50_000_000;

/// Frames in the ring now (what the producer filled and the card did not
/// take yet).
pub(super) fn ring_frames(producer: &rtrb::Producer<f32>) -> usize {
    (producer.buffer().capacity() - producer.slots()) / VBAN_CHANNELS
}

/// No block came: once the ring is down to its low mark
/// (`asio_state::conceal_frames`), silence behind it, under the splice's fade
/// out; more of it at each step until a block comes. The first piece is one
/// late block, counted and WARNed; the callbacks never run short.
pub(super) fn conceal(
    run: &mut Run,
    out: &AsioOut,
    now_100ns: i64,
    hand_offs: &mut HandOffs,
    warns: &mut WarnLimiter,
) {
    if !run.primed {
        return;
    }
    let ring = ring_frames(&run.producer);
    let frames = conceal_frames(ring, run.opened.buffer_frames, run.opened.rate);
    if frames == 0 {
        return;
    }
    if run.silence_frames.is_none() {
        let late = hand_offs.note_late();
        out.update(|l| l.status.late_blocks = late);
        if let Some(held_back) = warns.admit(now_100ns, WARN_EVERY_100NS) {
            log_late(&out.id, late, held_back);
        }
    }
    *run.silence_frames.get_or_insert(0) += frames;
    run.splice.insert(frames);
    let silence = run.splice.process(&[]);
    // The ring is all but empty: a few ms always fit.
    let _ = run.producer.push_partial_slice(silence);
}

/// The block fed last: its boundary and its latency, as it was placed.
#[derive(Clone, Copy, Debug)]
pub(super) struct Fed {
    pub(super) due_100ns: i64,
    pub(super) latency_100ns: i64,
    /// It was silence: sound after it, or it after sound, is a step.
    pub(super) silent: bool,
}

/// `next` is the program right after `last`: a slot later, give or take half
/// of one. Anything else is a jump of the program.
pub(super) fn follows(last: Fed, next: Fed) -> bool {
    (next.due_100ns - last.due_100ns - SLOT_100NS).abs() < SLOT_100NS / 2
}

/// Audio is missing between the two: `next` plays over half a slot earlier
/// against its boundary. A step of the wall moves the stamp and the hand-off
/// together, so it leaves the latency as it was.
pub(super) fn shorter(last: Fed, next: Fed) -> bool {
    last.latency_100ns - next.latency_100ns > SLOT_100NS / 2
}

/// How long the worker's loop may wait for the next block: a poll, less
/// when the ring reaches its low mark sooner.
pub(super) fn next_wait_100ns(run: &Run) -> i64 {
    if !run.primed {
        return POLL_100NS;
    }
    conceal_wait_100ns(
        ring_frames(&run.producer),
        run.opened.buffer_frames,
        run.opened.rate,
    )
}

/// A late block's WARN (`held_back`: those since the last WARN).
#[cfg_attr(test, mutants::skip)] // logging only; the decision is WarnLimiter's (tested)
fn log_late(id: &str, late_blocks: u64, held_back: u64) {
    warn!(
        id,
        late_blocks,
        held_back,
        "asio output: the next block did not come in time (a fault) — silence under fades until it does; what comes late plays whole, the ratio drains the lag"
    );
}

/// One program block into the ring (see the module doc); a hard re-centre
/// it made, if any.
pub(super) fn process(
    run: &mut Run,
    out: &AsioOut,
    device: &mut dyn AsioDevice,
    now_100ns: i64,
    block: ProgramBlock,
    hand_offs: &mut HandOffs,
) -> Option<Hard> {
    let ring = ring_frames(&run.producer);
    // The silence a late block costs ends with this one.
    let silence_frames = run.silence_frames.take();
    if run.primed {
        let margin = ring_margin_100ns(ring, run.opened.buffer_frames, run.opened.rate);
        let silence = frames_to_100ns(silence_frames.unwrap_or(0) as i64, run.opened.rate);
        hand_offs.came(margin - silence);
    }
    let seen = Observation {
        handled_100ns: now_100ns,
        stamp_100ns: block.due_100ns,
        buffered_frames: (ring + run.splice.held_frames()) as u64,
        pending_skip_frames: run.splice.pending_skip_frames() as u64,
        consumed_frames: device.consumed_frames(),
        silent: silence_frames.is_some(),
    };
    let latency_100ns = run.servo.latency_100ns(&seen);
    let action = run.servo.observe(seen);
    if let Err(e) = run.asrc.set_correction_ppm(action.correction_ppm) {
        warn!(id = %out.id, %e, "asio output: the resampler refused the servo's correction");
    }
    let next = Fed {
        due_100ns: block.due_100ns,
        latency_100ns,
        silent: block.sound().is_none(),
    };
    let last = run.fed.replace(Fed {
        latency_100ns: latency_100ns + action.recentre_100ns,
        ..next
    });
    let jump = !last.is_some_and(|last| follows(last, next));
    if jump || last.is_some_and(|last| last.silent != next.silent) {
        run.splice.mute_change(run.asrc.change_frames());
    }
    let missing = jump
        && action.recentre.is_none()
        && silence_frames.is_none()
        && last.is_some_and(|last| shorter(last, next));
    run.missing += u64::from(missing);
    let hard = action
        .recentre
        .or(missing.then_some(Recentre::Missing))
        .filter(|why| *why != Recentre::Prime)
        .map(|cause| Hard {
            cause,
            recentre_100ns: action.recentre_100ns,
            lateness_100ns: now_100ns - block.due_100ns,
            at_100ns: now_100ns,
        });
    let frames = frames_from_100ns(action.recentre_100ns, run.opened.rate);
    match frames.cmp(&0) {
        std::cmp::Ordering::Greater => run.splice.insert(frames.unsigned_abs() as usize),
        std::cmp::Ordering::Less => run.splice.skip(frames.unsigned_abs() as usize),
        std::cmp::Ordering::Equal => {}
    }
    let input = block.sound().unwrap_or(&run.zeros);
    let resampled = match run.asrc.process(input) {
        Ok(r) => r,
        Err(e) => {
            warn!(id = %out.id, %e, "asio output: the resampler refused a block");
            return hard;
        }
    };
    let spliced = run.splice.process(resampled);
    let (_, rest) = run.producer.push_partial_slice(spliced);
    run.overflows += (rest.len() / VBAN_CHANNELS) as u64;
    if !run.primed {
        device.mark_primed();
        run.primed = true;
        run.primed_at_100ns = now_100ns;
        // A silent run's ticks count from its first step (#229).
        if !run.clock_base {
            run.clock_base = true;
            run.consumed_at_prime = device.consumed_frames();
        }
    }
    out.update(|l| {
        l.blocks_sent += 1;
        l.status.thin_margins = hand_offs.thin();
        l.status.margin_us = hand_offs.margin_us();
    });
    hard
}

/// A hard re-centre's WARN (`held_back`: those since the last WARN).
#[cfg_attr(test, mutants::skip)] // logging only; the decision is WarnLimiter's (tested)
pub(super) fn log_hard(id: &str, h: &Hard, held_back: u64) {
    let s = h.status(h.at_100ns);
    warn!(
        id,
        cause = s.cause,
        ms = s.ms,
        lateness_ms = s.lateness_ms,
        held_back,
        "asio output: a hard re-centre (a fault) — too little buffered (deficit: a program boundary is missing, or a delayed output played over 4 slots early) or too much (excess: over 11 slots late): silence inserted (+) or audio skipped (−) under fades; missing: a program boundary is missing on a late or delayed output, faded over (0 ms)"
    );
}
