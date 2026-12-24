//! Windows-only paced heartbeat glue (#168 output-side split).
//!
//! The output side itself — the emit→output [`SharedHandoff`], the
//! [`HandoffSink`](crate::playback::paced_output::HandoffSink) the pacer emits
//! through and the pipeline-lifetime consumer — is the cross-platform
//! `paced_output.rs`, so Linux tests drive it. What stays here is the paced
//! health heartbeat, which reads the output's snapshot and sends the Windows
//! pipeline's `PipelineEvent`, and the song's summary at its end. Box-verified, `mutants::skip` glue.

use std::time::Instant;

use tracing::info;

use crate::playback::ndi_health::{AudioStats, PacingStats, PlaybackStateLabel};
use crate::playback::paced_output::SharedHandoff;
use crate::playback::pacer::Pacer;
use crate::playback::pipeline::{DecodeResult, PipelineEvent, classify_bad_poll};
use crate::playback::submit_handoff::merge_pacing_stats;

/// Emit a health heartbeat on the PACED path (#168), reading the paced
/// output's snapshot (its consumer delivers the boundaries). `late_frames` /
/// `max_late_us` / `iter_p99` / `dropped` come from the merged pacer + output
/// stats, and the frame / last-delivery fields from the output's snapshot.
/// `nominal_fps` is the fixed genlock grid; `source_fps` is the DECODER's rate
/// (#168 r6b), passed in by the caller — the lock rule reads `source_fps`, not
/// the grid-valued `nominal_fps`.
#[cfg_attr(test, mutants::skip)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_heartbeat_paced(
    handoff: &SharedHandoff,
    event_tx: &tokio::sync::mpsc::UnboundedSender<(i64, PipelineEvent)>,
    playlist_id: i64,
    state: PlaybackStateLabel,
    last_heartbeat: &mut Instant,
    consecutive_bad_polls: &mut u32,
    pacer_stats: PacingStats,
    audio: AudioStats,
    source_fps: f32,
    prev_total: &mut u64,
    prev_instant: &mut Instant,
) {
    let (submit, last_submit_ts) = handoff.snapshot();
    let pacing = merge_pacing_stats(pacer_stats, &submit);

    let total = submit.submitted;
    let now = Instant::now();
    let window_secs = now.duration_since(*prev_instant).as_secs_f32().max(0.001);
    let window_frames = total.saturating_sub(*prev_total);
    let observed_fps = window_frames as f32 / window_secs;
    let nominal_fps = sp_core::genlock::GENLOCK_GRID_FPS as f32;

    let bad = classify_bad_poll(&state, observed_fps, nominal_fps, last_submit_ts, now);
    if bad {
        *consecutive_bad_polls = consecutive_bad_polls.saturating_add(1);
    } else {
        *consecutive_bad_polls = 0;
    }

    let _ = event_tx.send((
        playlist_id,
        PipelineEvent::HealthSnapshot {
            frames_submitted_total: total,
            frames_submitted_last_5s: window_frames as u32,
            observed_fps,
            nominal_fps,
            source_fps,
            last_submit_ts,
            last_heartbeat_ts: now,
            consecutive_bad_polls: *consecutive_bad_polls,
            reported_state: state,
            pacing,
            audio,
            // #147 r9: SongPlayer's own page faults/min + working set (MiB),
            // sampled process-wide at most once a minute (`proc_mem::gauge`),
            // on the per-minute `pipeline: loop-stats` line.
            loop_stats: crate::playback::loop_stats::LoopStats {
                proc_mem: crate::playback::proc_mem::gauge(),
            },
        },
    ));
    *prev_total = total;
    *prev_instant = now;
    *last_heartbeat = now;
}

/// One INFO line summarising a song's paced emission (#147 lane 3, change 4):
/// per-song DELTAS of the accumulating pacer counters (the health doc keeps the
/// cumulative values) plus the per-song lag/iteration gauges. Emitted once at
/// every song-end (EOS / stop / next / shutdown). `iter_p99_us >= interval`
/// (≈ 33_333 µs @30 fps) is the "decoder couldn't keep up" signal that drives
/// `max_lag_slots` up and forces the re-anchor. `(base, s)` = the pacing
/// counters at the song's start and at its end (a natural end reads them
/// before its play-out, whose frozen repeats are not the song's). The
/// underruns are this song's too, by phase (#257: until then the line carried
/// the pipeline's lifetime total under `audio_underruns`).
pub(crate) fn log_song_summary(
    pacer: &Pacer,
    (base, s): (&PacingStats, &PacingStats),
    audio_base: &AudioStats,
    song_start: Instant,
    playlist_id: i64,
    reason: &str,
) {
    let a = pacer.audio_stats();
    info!(
        playlist_id,
        reason,
        emits = s.seq.saturating_sub(base.seq),
        repeats = s.repeats.saturating_sub(base.repeats),
        dropped = s.dropped.saturating_sub(base.dropped),
        resyncs = s.resyncs.saturating_sub(base.resyncs),
        relatches = s.relatches.saturating_sub(base.relatches),
        max_lag_slots = pacer.max_lag_slots(),
        iter_p50_us = pacer.iter_p50_us(),
        iter_p99_us = pacer.iter_p99_us(),
        // Paced audio (#148 v2): the last A/V media offset, this song's drop/pad
        // corrections, and this song's underruns, by phase (#257).
        av_align_err_ms = s.av_align_err_ms,
        av_corrections = s.av_corrections.saturating_sub(base.av_corrections),
        audio_underruns = a.underruns.saturating_sub(audio_base.underruns),
        underruns_start = a.underruns_start.saturating_sub(audio_base.underruns_start),
        underruns_mid = a.underruns_mid.saturating_sub(audio_base.underruns_mid),
        underruns_end = a.underruns_end.saturating_sub(audio_base.underruns_end),
        duration_s = song_start.elapsed().as_secs_f32(),
        "paced: song summary"
    );
}

/// #277: the song's video ended early after its `Started`: a failure, never
/// its natural end. Its summary says `early-end` (`base` = the pacing and
/// audio counters at the song's start), there is no play-out (the rest of
/// its audio is no end underrun), and its `Error` carries
/// `early_end::after_start`'s mark: it answers no Play.
#[cfg_attr(test, mutants::skip)]
pub(crate) fn ended_early(
    pacer: &Pacer,
    (summary_base, audio_base): (&PacingStats, &AudioStats),
    song_start: Instant,
    playlist_id: i64,
    reason: &str,
) -> DecodeResult {
    let base = (summary_base, &pacer.stats());
    log_song_summary(
        pacer,
        base,
        audio_base,
        song_start,
        playlist_id,
        "early-end",
    );
    DecodeResult::Error(crate::playback::early_end::after_start(reason))
}
