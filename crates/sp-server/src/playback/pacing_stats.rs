//! Boundary-paced emission telemetry ([`PacingStats`], #147), split out of
//! `ndi_health.rs` to keep that file under the 1000-line cap. Re-exported from
//! `ndi_health`, so every `ndi_health::PacingStats` path stays valid.

use serde::{Deserialize, Serialize};

/// Boundary-paced emission telemetry (#147), surfaced on
/// `GET /api/v1/ndi/health` as `pacing`. The `Pacer` (`playback/pacer.rs`)
/// fills the scheduling values and the paced output's consumer the
/// output-side ones (`submit_handoff::merge_pacing_stats`); `enabled=false` +
/// all-zero is the default before the first heartbeat.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct PacingStats {
    /// Whether boundary-paced emission is active for this pipeline.
    pub enabled: bool,
    /// Monotonic count of boundaries serviced (one frame emitted per boundary).
    pub seq: u64,
    /// Emits that landed a full interval or more past their boundary.
    pub late_frames: u64,
    /// Worst emit lateness observed (µs).
    pub max_late_us: u64,
    /// 99th-percentile emit jitter (emit − boundary, µs) over the recent window.
    pub jitter_p99_us: u64,
    /// #289 step 0: every emit's lateness against its boundary since the
    /// pipeline started, in fixed µs buckets (`emit_lateness.rs`).
    pub emit_late_hist: crate::playback::emit_lateness::EmitLateHist,
    /// Last-frame repeats emitted on decoder underrun (one per starved boundary).
    pub repeats: u64,
    /// Grid resyncs — a lag beyond the catch-up bound with nothing buffered.
    pub resyncs: u64,
    /// Backward-clock-step re-latches.
    pub relatches: u64,
    /// Decoded frames dropped as older-than-boundary (e.g. 60→30 decimation).
    pub dropped: u64,
    /// Current lag at the last emit: whole grid slots the serviced boundary sat
    /// behind `floor(now)` (#147 lane 3). A slow file decoder (`iter_cost >=
    /// interval`) drives this up until the playback re-anchor bounds it; a
    /// growing `lag_slots` is the direct signal of the box-test-1 failure, where
    /// `jitter_p99_us` (which measures emit − boundary lateness) merely mirrored
    /// it. Signed because it is a gauge, always `>= 0` in practice.
    pub lag_slots: i64,
    /// 99th-percentile per-iteration decode+submit cost (µs) over the recent
    /// window (#147 lane 3). `iter_cost >= interval` (≈ 33_333 µs @30 fps) is the
    /// condition under which catch-up can never gain on the wall clock, so this
    /// is the honest "can the decoder keep up?" signal, distinct from
    /// `jitter_p99_us` (emit − boundary lateness).
    pub iter_p99_us: u64,
    /// 99th-percentile pre-decode (`prepare`) duration (µs) over the recent
    /// window (#147 lane 4). Decode moved AHEAD of the boundary — `prepare`
    /// decodes the next due frame right after each emit, off the critical path,
    /// so `late_frames` collapses to ~0 while this gauges whether the decoder can
    /// still produce a frame inside one slot. `prep_p99_us >= interval`
    /// (≈ 33_333 µs @30 fps) means it cannot keep up and lag will grow until the
    /// re-anchor bounds it (the same signal `iter_p99_us` was, now measured where
    /// the decode actually happens).
    pub prep_p99_us: u64,
    /// #148: audio − picture media offset (ms) at the last paced boundary, before
    /// its correction; + = audio ahead.
    pub av_align_err_ms: f64,
    /// #148: boundaries whose audio was dropped/padded onto the picture (cumulative).
    pub av_corrections: u64,
    /// #148: samples dropped + padded by that alignment (cumulative).
    pub av_corrected_samples: u64,
    /// #148 v5: mean over the last complete UTC minute of `audio_block_media_start
    /// − emitted_frame_pts` (ms) at every productive paced boundary: the media
    /// time of the first audio sample handed to NDI minus the pts of the frame
    /// handed with it (a repeat uses the repeated frame). + = the audio LEADS
    /// the picture (the gate's sign). 0 for a minute with no timed boundary.
    pub av_frame_offset_ms: f64,
    /// #148 v5: smallest `av_frame_offset` (ms) in that minute.
    pub av_frame_offset_min_ms: f64,
    /// #148 v5: largest `av_frame_offset` (ms) in that minute.
    pub av_frame_offset_max_ms: f64,
    /// #147: largest monotonic↔UTC re-anchor delta (µs) the pacer's wall clock
    /// MEASURED, i.e. the step an unbounded re-anchor would have taken. The
    /// applied step is capped at 1 ms (`WallAnchorStats::max_step_us`).
    pub wall_anchor_max_step_us: u64,
    /// #147: anchor samples whose best bracket was still wider than 200 µs
    /// (every attempt preempted), cumulative.
    pub wall_anchor_wide_brackets: u64,
    /// #147: correction (µs) slewed in through clamped (> 1 ms) re-anchors
    /// instead of stepped, cumulative.
    pub wall_anchor_slewed_us: u64,
    /// #147: confirmed UTC steps (a dantesync fleet date step), forward AND
    /// backward, the pacer's wall followed in ONE re-anchor, cumulative.
    pub wall_anchor_steps_followed: u64,
    /// #147: the total step (µs) of the last followed UTC step, signed
    /// (negative = backward); 0 before any.
    pub wall_anchor_last_step_us: i64,
    /// #147: followed steps whose TIMELINE movement was a hold (a subset of
    /// `wall_anchor_steps_followed`), cumulative. Since #224 part 2 a date
    /// step relabels and never holds; this counts only residues of at most
    /// ~4 ms.
    pub wall_anchor_holds_followed: u64,
    /// #147: how long (µs) the last such hold froze the pacer's wall (and so
    /// paused the output); 0 before any.
    pub wall_anchor_last_hold_us: u64,
    /// #224: step probes over 2 ms the pacer's wall rejected (a wide probe,
    /// or a confirming sample that was wide or measured another step),
    /// cumulative.
    pub wall_anchor_probes_rejected: u64,
    /// #224: µs from the first over-2 ms probe of the last followed step to
    /// its follow; ≈ 0 when the step is followed at the boundary it is first
    /// seen, one boundary (~33 333) per rejected probe before it.
    pub wall_anchor_detect_to_follow_us: u64,
    /// #224 part 2: whole slots the pacer wall's timeline sits behind the
    /// fleet labels (K_w, signed; the sum of every followed date step's
    /// N = ⌊S/slot⌋). Every wall reads the same value once it followed.
    pub fleet_shift_slots: i64,
    /// #224 part 2: the remainder r (µs) of the last date step the pacer
    /// wall followed, the step minus its whole slots (0 ≤ r ≤ one slot for
    /// the wall that registered it; a wall that adopted another wall's N for
    /// a reading up to 3 ms off, or applied a step under 3 ms on its own,
    /// shows that residue too; adopting several epochs at once keeps up to
    /// one slot of each: −3 ms … (epochs applied) slots + 3 ms).
    pub last_regrid_remainder_us: i64,
    /// #147: grid slots nobody serviced across a song change / stop / idle
    /// transition (the pipeline-lifetime submit consumer). Must read 0.
    pub song_change_unserviced_slots: u64,
    /// #147: boundaries the submit consumer serviced itself (held picture +
    /// silence) between two scopes, cumulative.
    pub consumer_fill_pairs: u64,
    /// #150: seeks, each counted when its first frame at the new position
    /// went out, cumulative. The genlock lock window (`lock_state.rs`)
    /// starts over when it moves, so a seek never reads DEGRADED off the
    /// slots before it, nor off its own refill.
    pub seeks: u64,
    /// #378: boundaries a slideshow item went out blended under the picture
    /// before it (`pacer_crossfade.rs`), cumulative: a live crossfade's
    /// evidence even off program.
    #[serde(default)]
    pub crossfade_boundaries: u64,
    /// #391: boundaries a pre-roll filled while the next song or item opened,
    /// cumulative: with the standby black, or holding the picture before it
    /// (a presentation's hand switch, the slideshow's crossfade). A hand
    /// switch between photos adds none to `black` (the live gate reads it
    /// off program).
    #[serde(default)]
    pub preroll_boundaries: PrerollCounts,
}

/// #391: what a pre-roll's boundaries showed ([`PacingStats::preroll_boundaries`]).
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct PrerollCounts {
    /// Boundaries that showed the standby black.
    pub black: u64,
    /// Boundaries that held the picture before the switch.
    pub held: u64,
}
