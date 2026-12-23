//! Windows-only boundary-paced decode driver (#147).
//!
//! A playlist's only decode path since #221 lane 3 deleted the SDK-clocked
//! one (`decode_and_send` and its `genlock_pacing` switch). It drives the pure
//! [`Pacer`](crate::playback::pacer::Pacer): sleep-until-boundary on the wall
//! clock, decode forward per the presentation rule, and emit exactly one video
//! frame per grid boundary stamped with the floored boundary wall time. The MF
//! decode is Windows-only; the scheduling DECISIONS all live in the
//! (cross-platform, Linux-tested) `Pacer`, and every boundary goes through the
//! pipeline's paced output to the program bus (#221 lane 3: a playlist has no
//! NDI output of its own).

use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, TryRecvError};
use sp_core::presentation_trim::Part;
use tracing::{debug, error, info, warn};

use crate::playback::decode_thread::spawn_decode_thread;
use crate::playback::ndi_health::{AudioStats, PacingStats, PlaybackStateLabel};
use crate::playback::paced_output::{InstalledBus, PacedFeed, PipelineOutput, SharedHandoff};
use crate::playback::paced_producer::{
    DecodeProducer, LATE_POLL, Next, QueuedFrame, fades_its_picture, picture_is_late, play_from,
    preroll_is_over, start_song,
};
use crate::playback::pacer::{
    Pacer, PrerollGate, ServiceOutcome, Standby, StandbyBlack, open_paced_decoder, plan_sleep_100ns,
};
use crate::playback::pacer_queue::{ProducerAction, SharedQueue};
use crate::playback::pacer_spin::spin_to_boundary;
use crate::playback::pipeline::{
    DecodeResult, PipelineCommand, PipelineEvent, should_run_heartbeat,
};
// The song-start pre-roll's standby black: the idle fill's 1080p size (#147).
use crate::playback::pipeline_paced_idle::{IDLE_H as STANDBY_H, IDLE_W as STANDBY_W};
use crate::playback::pipeline_paced_submit::emit_heartbeat_paced;

/// Look-ahead depth of the decode queue (#147 box test 4 fix). ≥ 8 frames ≈
/// 330 ms at 24 fps (> 3× the observed 93–111 ms decode p99), so a decode-tail
/// spike while the #162 stems child is resident is absorbed by the buffer instead
/// of landing as a late boundary emit. 12 gives comfortable headroom (~500 ms at
/// 24 fps, ~66 MB of NV12 per playing pipeline).
pub(crate) const DECODE_QUEUE_BOUND: usize = 12;

/// Request a 1 ms Windows multimedia timer so the paced sleep granularity is
/// ~1 ms rather than the default ~15.6 ms. Called at the start of every
/// paced pipeline thread and of the program output, NDI input, VBAN and ASIO
/// output threads; a VBAN or ASIO output's thread is started anew at every
/// rebuild of its entry (#233), so the request repeats with each rebuild.
/// `timeBeginPeriod`/`timeEndPeriod` are ref-counted per process; the
/// matching `timeEndPeriod` is intentionally omitted: the resolution stays
/// 1 ms either way, the count only grows by one per started thread. winmm
/// is always present on Windows.
///
/// Windows 11 stops honouring the request of a process whose windows are all
/// invisible, and SongPlayer's window is hidden, so the process opts out of
/// that first (#285: with DVS's services stopped nothing else kept the timer
/// fast, and the program played at 0.71 speed on hardware decode).
pub(crate) fn request_high_res_timer() {
    #[repr(C)]
    struct PowerThrottlingState {
        version: u32,
        control_mask: u32,
        state_mask: u32,
    }
    const PROCESS_POWER_THROTTLING: i32 = 4;
    const IGNORE_TIMER_RESOLUTION: u32 = 0x4;
    #[link(name = "winmm")]
    unsafe extern "system" {
        fn timeBeginPeriod(u_period: u32) -> u32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut std::ffi::c_void;
        fn SetProcessInformation(
            process: *mut std::ffi::c_void,
            class: i32,
            info: *const std::ffi::c_void,
            size: u32,
        ) -> i32;
    }
    let state = PowerThrottlingState {
        version: 1,
        control_mask: IGNORE_TIMER_RESOLUTION,
        state_mask: 0,
    };
    // SAFETY: the pseudo handle needs no close, and `state` is the struct
    // this class documents, alive for the call. winmm.timeBeginPeriod is a
    // leaf call with no invariants beyond a valid period; 1 ms is in range.
    let honoured = unsafe {
        let ok = SetProcessInformation(
            GetCurrentProcess(),
            PROCESS_POWER_THROTTLING,
            (&raw const state).cast(),
            size_of::<PowerThrottlingState>() as u32,
        );
        timeBeginPeriod(1);
        ok != 0
    };
    info!(
        honoured,
        "requested 1 ms system timer (timeBeginPeriod) for genlock pacing"
    );
}

/// Sleep the monotonic clock until ~2 ms before `until_100ns` (wall-clock
/// 100 ns), then spin to the boundary. The spin stays within
/// `pacer_spin::SPIN_BUDGET`. After that it yields `SPIN_YIELD` per check until
/// the wall reaches the boundary (through a hold and the slot after it). The
/// coarse wait is clamped to 1 s and a backward clock jump escapes without
/// spinning (#147 change 4, via the pure [`plan_sleep_100ns`]), so a clock step
/// never parks the send thread.
pub(crate) fn sleep_to_boundary(pacer: &Pacer, until_100ns: i64) {
    let interval = pacer.interval_100ns();
    const SPIN_MARGIN_100NS: i64 = 20_000; // ~2 ms
    let plan = plan_sleep_100ns(pacer.now_100ns(), until_100ns, interval);
    if plan.relatch {
        // Clock stepped backward — do not spin; return so the loop re-latches.
        return;
    }
    if plan.sleep_100ns > SPIN_MARGIN_100NS {
        let coarse_100ns = plan.sleep_100ns - SPIN_MARGIN_100NS;
        std::thread::sleep(Duration::from_nanos((coarse_100ns * 100) as u64));
    }
    // Spin the last ~2 ms to hit the boundary precisely; bail on a backward jump
    // (delta grows past one interval) so a clock step never spins forever. A
    // wait that outlasts the 3 ms spin budget met a wall that stood still (a
    // followed hold). From then on each check yields 1 ms until the wall reaches
    // the boundary, through the hold and the slot after it, instead of burning a
    // core (#147 follow-up).
    let spin = spin_to_boundary(pacer, until_100ns, |_, _| {});
    if spin.yields > 0 {
        info!(
            yields = spin.yields,
            spins = spin.spins,
            "paced: the wall stood still through a boundary wait — yielded 1 ms per check instead of spinning (#147)"
        );
    }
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
fn log_song_summary(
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
fn ended_early(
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

/// The decode PRODUCER thread (#147 producer/consumer split). Owns the ENTIRE
/// MediaFoundation decoder lifecycle on ITS thread (COM STA affinity — the thread
/// that opens the reader must be the one that decodes / seeks / drops it), pulls
/// frames as fast as the bounded queue allows (blocking on backpressure), and
/// pushes them for the emit thread to pop at grid boundaries. Reports the media
/// duration, the source fps and where the song really starts (#217: 0 when the
/// start seek failed), or an open error, back over `open_tx`, and where the song
/// plays on from after each seek to the engine (`PipelineEvent::Seeked`, #217).
/// What it pushes (each frame, then past the video's end the held last frame
/// with the audio still to play, #257) and the preview offers are built by
/// [`DecodeProducer`] (`paced_producer.rs`, Linux-tested) — off the
/// time-critical emit/submit path (`preview.md`). Exits on a Stop from the
/// consumer, dropping the decoder on this thread. #223 S3b: the reader opens in
/// `mode` (`video_hw_decode`'s as applied when the song opens, or #279 P3a
/// GPU-resident on the pipeline's producer: `gpu_resident::PipelineGpu`);
/// #282: under the decode cap applied then (`max_resolution`), so a picture
/// larger than the cap's box is decoded scaled.
#[cfg_attr(test, mutants::skip)]
#[allow(clippy::too_many_arguments)]
fn run_decode_producer(
    video_path: std::path::PathBuf,
    audio_path: std::path::PathBuf,
    (start, from_black_ms): ((Option<u64>, Part), u64),
    shared: Arc<SharedQueue<QueuedFrame>>,
    open_tx: crossbeam_channel::Sender<Result<(u64, f32, u64), String>>,
    taps: crate::playback::preview::preview_stream::DecodeTaps,
    playlist_id: i64,
    event_tx: tokio::sync::mpsc::UnboundedSender<(i64, PipelineEvent)>,
    mode: sp_decoder::DecodeMode,
) {
    use sp_decoder::MediaFoundationVideoReader;

    // #223 S3b: a change of the mode applies from the next song. The reader
    // falls back to software on its own (WARN).
    // #282: the decode cap too (a refused scaled open plays unscaled, WARN).
    let decode = crate::playback::video_decode::global();
    let cap = Some(decode.max_height());
    // #279 P3a: the producer's ring, for the song's INFO line.
    let producer = match &mode {
        sp_decoder::DecodeMode::GpuResident(producer) => Some(Arc::clone(producer)),
        _ => None,
    };
    // #318: the video reader on its own thread (open / read / seek / drop all
    // there), so a blocked read never holds up the audio.
    let open_path = video_path.clone();
    let opened = sp_decoder::ThreadedVideo::spawn(
        |body| spawn_decode_thread(format!("paced-video-{playlist_id}"), body).map(drop),
        video_path.display().to_string(),
        move || {
            let reader = MediaFoundationVideoReader::open_with(&open_path, mode, cap)?;
            let codec = reader.codec();
            Ok((Box::new(reader) as Box<dyn sp_decoder::VideoStream>, codec))
        },
    );
    let (video_reader, codec) = match opened {
        Ok(v) => v,
        Err(e) => {
            let _ = open_tx.send(Err(format!(
                "failed to open video {}: {e}",
                video_path.display()
            )));
            return;
        }
    };
    // #14/#186: karaoke-aware audio source (plain mix or live StemMixReader with mix fallback).
    let audio_stream = match crate::stems::reader::open_audio_stream(
        &audio_path,
        &crate::stems::control::global(),
    ) {
        // #242: the playlist's own volume + EQ, after the stem mix and
        // before the preview tap and the pacer.
        Ok(a) => crate::playback::playlist_fx::wrap(a, playlist_id),
        Err(e) => {
            let _ = open_tx.send(Err(format!(
                "failed to open audio {}: {e}",
                audio_path.display()
            )));
            return;
        }
    };
    // #148 v4: audio read PACED_AUDIO_LEAD_MS ahead of each frame, a cushion in
    // the pacer's media-aligned grid buffer that rides out a video decode stall.
    let mut decoder = match open_paced_decoder(Box::new(video_reader), audio_stream) {
        Ok(d) => d,
        Err(e) => {
            let _ = open_tx.send(Err(format!("open_paced_decoder failed: {e}")));
            return;
        }
    };

    // PTS origin: where the song really starts (#217: 0 when the start seek
    // failed), so decoded PTS is 0-based. It goes to the emit thread with the
    // open result, and `Started` reports it. #376: a trimmed item whose start
    // seek fails is a failed open, never a play from 0:00.
    let start_ms = match start_song(&mut decoder, start, playlist_id) {
        Ok(ms) => ms,
        Err(e) => {
            let _ = open_tx.send(Err(format!("{}: {e}", video_path.display())));
            return;
        }
    };
    // #392: an item switched in from black fades in from it.
    let mut items = DecodeProducer::new(start_ms).fading_in_from_black(from_black_ms);

    // #378: a photo reports the time it stands, not its 1 s clip.
    let duration_ms = super::paced_producer::reported_duration_ms(decoder.duration_ms(), &start.1);
    // #168 r6b: report the DECODER's source fps alongside the duration so the
    // paced heartbeat can carry the source's own rate to the lock rule (the
    // heartbeat's `nominal_fps` is the grid, never the source).
    let (num, den) = decoder.frame_rate();
    let source_fps = if den == 0 {
        0.0
    } else {
        num as f32 / den as f32
    };
    if open_tx
        .send(Ok((duration_ms, source_fps, start_ms)))
        .is_err()
    {
        return; // the emit thread is already gone
    }

    // #318: the next picture is waited for only while it is not due; then
    // the audio goes on on the held picture (`paced_producer::poll_item`).
    let period_ms = decoder.frame_period_ms();
    let mut late_seen = (decoder.late_counts(), false);
    loop {
        let look = shared.producer_look();
        match look.action {
            ProducerAction::Continue => {}
            ProducerAction::Seek {
                position_ms,
                epoch: new_epoch,
            } => {
                producer_seek(
                    &mut decoder,
                    &mut items,
                    position_ms,
                    new_epoch,
                    &event_tx,
                    playlist_id,
                );
                continue;
            }
            ProducerAction::Stop => return,
        }
        let in_run = decoder.in_late_run();
        let late = picture_is_late(look.queued, look.since_last_pop_us, period_ms, in_run);
        // #15/#178: each item is offered to BOTH preview taps here, on the
        // PRODUCER thread. No viewer => a couple of relaxed atomic loads.
        let next = items.poll_item(&mut decoder, &taps, Some(LATE_POLL), late);
        let in_run = decoder.in_late_run();
        log_late_run(&mut late_seen, decoder.late_counts(), in_run, playlist_id);
        match next {
            Ok(Next::NotReady) => {}
            Ok(Next::Item(item)) => {
                // #279 P3a: the song's first frame's kind, and a fall back.
                if let Some(kind) = items.take_kind_change() {
                    let ring = producer.as_ref().map(|p| p.stats());
                    crate::playback::gpu_resident::note_song_path(
                        playlist_id,
                        kind.gpu,
                        kind.first,
                        codec.as_deref(),
                        kind.size,
                        ring,
                    );
                }
                match shared.producer_push(item, items.epoch()) {
                    ProducerAction::Continue => {}
                    ProducerAction::Seek {
                        position_ms,
                        epoch: new_epoch,
                    } => producer_seek(
                        &mut decoder,
                        &mut items,
                        position_ms,
                        new_epoch,
                        &event_tx,
                        playlist_id,
                    ),
                    ProducerAction::Stop => return,
                }
            }
            Ok(Next::End) => {
                // #277: the picture stopped long before the video's own
                // duration: the song FAILED (`early_end.rs`), never ended.
                if let Some(early) = items.early_end() {
                    let file = video_path.file_name().map_or_else(
                        || video_path.display().to_string(),
                        |name| name.to_string_lossy().into_owned(),
                    );
                    warn!(
                        playlist_id,
                        file = %file,
                        ended_at_ms = early.at_ms,
                        duration_ms = early.duration_ms,
                        "paced producer: the video ended long before its duration - an early end, the song fails (#277)"
                    );
                    shared.producer_failed(early.reason(&file));
                }
                if producer_drain_wait(&mut decoder, &shared, &mut items, &event_tx, playlist_id) {
                    return;
                }
            }
            Err(e) => {
                error!(playlist_id, %e, "paced producer: decode error");
                if producer_drain_wait(&mut decoder, &shared, &mut items, &event_tx, playlist_id) {
                    return;
                }
            }
        }
    }
}

/// #318: one WARN when the next picture became late and the audio went on
/// on the held picture, one INFO once the decoder's late run ended (a
/// picture past its line, or a seek). `seen` = the decoder's `late_counts`
/// at the last look and whether this log saw the run open; `in_run` =
/// `SplitSyncedDecoder::in_late_run` after the look.
#[cfg_attr(test, mutants::skip)]
fn log_late_run(seen: &mut ((u64, u64), bool), now: (u64, u64), in_run: bool, playlist_id: i64) {
    if now.0 > seen.0.0 && !seen.1 {
        warn!(
            playlist_id,
            late_steps = now.0,
            "paced producer: the next picture is late - the audio goes on on the held picture (#318)"
        );
        seen.1 = true;
    } else if seen.1 && !in_run {
        info!(
            playlist_id,
            late_steps = now.0,
            late_frames_dropped = now.1,
            "paced producer: the late run ended - the picture is back or a seek moved on, the late frames dropped (#318)"
        );
        seen.1 = false;
    }
    seen.0 = now;
}

/// Apply a producer-side seek ([`DecodeProducer::seek`]: the decoder, the new
/// PTS origin where the song really plays on from, #217, and the new epoch),
/// then report that position to the engine (`PipelineEvent::Seeked`): the
/// song's title clock moves on it. Sent before the next frame is decoded, and
/// the emit thread joins this producer before the next song opens, so the
/// report comes after this song's `Started` and before the next song's.
#[cfg_attr(test, mutants::skip)]
fn producer_seek(
    decoder: &mut sp_decoder::SplitSyncedDecoder,
    items: &mut DecodeProducer,
    position_ms: u64,
    new_epoch: u64,
    event_tx: &tokio::sync::mpsc::UnboundedSender<(i64, PipelineEvent)>,
    playlist_id: i64,
) {
    let real = items.seek(decoder, position_ms, new_epoch, playlist_id);
    let seeked = PipelineEvent::Seeked { position_ms: real };
    let _ = event_tx.send((playlist_id, seeked));
}

/// The song's end (its audio played, #257) / a decode error: mark
/// end-of-stream, then BLOCK until the consumer requests a seek (scrub after
/// end) or a stop. Returns `true` when the producer should exit its thread.
/// `Continue` is never returned by `wait_after_eos`.
#[cfg_attr(test, mutants::skip)]
fn producer_drain_wait(
    decoder: &mut sp_decoder::SplitSyncedDecoder,
    shared: &Arc<SharedQueue<QueuedFrame>>,
    items: &mut DecodeProducer,
    event_tx: &tokio::sync::mpsc::UnboundedSender<(i64, PipelineEvent)>,
    playlist_id: i64,
) -> bool {
    shared.producer_eos();
    match shared.wait_after_eos() {
        ProducerAction::Stop => true,
        ProducerAction::Seek {
            position_ms,
            epoch: new_epoch,
        } => {
            producer_seek(
                decoder,
                items,
                position_ms,
                new_epoch,
                event_tx,
                playlist_id,
            );
            false
        }
        ProducerAction::Continue => false,
    }
}

/// What a song's decode producer opens (`spawn_producer`).
struct SongInput<'a> {
    video_path: &'a std::path::Path,
    audio_path: &'a std::path::Path,
    /// The start position and the item's points (#376).
    start: (Option<u64>, Part),
    /// #392: how long the item fades in from black (`Pacer::arm_switch`).
    from_black_ms: u64,
    playlist_id: i64,
}

/// Spawn the song's decode producer (`run_decode_producer`) on its own
/// decode thread: it owns the decoder on its STA thread and fills the
/// bounded look-ahead queue. The bench's decode thread starts the same way
/// (#223 S0); the producer reports each seek's real position (#217,
/// `Seeked`).
#[cfg_attr(test, mutants::skip)]
fn spawn_producer(
    song: &SongInput<'_>,
    shared: &Arc<SharedQueue<QueuedFrame>>,
    open_tx: crossbeam_channel::Sender<Result<(u64, f32, u64), String>>,
    taps: &crate::playback::preview::preview_stream::DecodeTaps,
    event_tx: &tokio::sync::mpsc::UnboundedSender<(i64, PipelineEvent)>,
    mode: sp_decoder::DecodeMode,
) -> std::thread::JoinHandle<()> {
    let shared = shared.clone();
    let taps = taps.clone();
    let video_path = song.video_path.to_path_buf();
    let audio_path = song.audio_path.to_path_buf();
    let event_tx = event_tx.clone();
    let (start, playlist_id) = (song.start, song.playlist_id);
    let from_black_ms = song.from_black_ms;
    spawn_decode_thread(format!("paced-decode-{playlist_id}"), move || {
        run_decode_producer(
            video_path,
            audio_path,
            (start, from_black_ms),
            shared,
            open_tx,
            taps,
            playlist_id,
            event_tx,
            mode,
        );
    })
    .expect("spawn paced decode producer thread")
}

/// Boundary-paced EMIT loop (#147 producer/consumer split). The command / event
/// contract of the deleted SDK-clocked `decode_and_send`, but the cadence is the wall-clock grid
/// and the decode happens on a dedicated producer thread ([`run_decode_producer`])
/// that fills a bounded look-ahead queue — box test 4 (2026-09-15) proved a
/// one-frame synchronous look-ahead cannot hold the grid on this box while the
/// #162 stems child is resident. The emit thread only POPS the pre-decoded frame
/// due at the boundary; the `Pacer` decision layer (presentation rule, catch-up,
/// resync, re-anchor, audio grid) is unchanged.
#[cfg_attr(test, mutants::skip)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn decode_and_send_paced(
    cmd_rx: &Receiver<PipelineCommand>,
    output: &mut PipelineOutput<InstalledBus>,
    pacer: &mut Pacer,
    video_path: &std::path::Path,
    audio_path: &std::path::Path,
    event_tx: &tokio::sync::mpsc::UnboundedSender<(i64, PipelineEvent)>,
    playlist_id: i64,
    paused: &mut bool,
    last_heartbeat: &mut Instant,
    consecutive_bad_polls: &mut u32,
    start: (Option<u64>, Part),
    taps: &crate::playback::preview::preview_stream::DecodeTaps,
) -> DecodeResult {
    // Spawn the decode producer — it owns the decoder on its own STA thread and
    // fills the bounded look-ahead queue.
    let shared: Arc<SharedQueue<QueuedFrame>> = Arc::new(SharedQueue::new(DECODE_QUEUE_BOUND));
    let (open_tx, open_rx) = crossbeam_channel::bounded::<Result<(u64, f32, u64), String>>(1);
    // #378: a presentation item crossfades (or, at fade 0, cuts) in from
    // the picture before it (its pre-roll holds that picture); a song
    // forgets it (#391 review). #392: armed BEFORE the producer starts: an
    // item with nothing on the wall to crossfade from fades in from black,
    // its first pictures darkened by the producer.
    let from_black_ms = pacer.arm_switch(&start.1);
    // #279 P3a: GPU-resident when `video_decode` = gpu takes effect.
    // #376 / #392: an item whose pictures fade needs them in RAM.
    let mode = if fades_its_picture(&start.1, from_black_ms) {
        crate::playback::video_decode::global().mode()
    } else {
        output.gpu().song_mode()
    };
    let song = SongInput {
        video_path,
        audio_path,
        start,
        from_black_ms,
        playlist_id,
    };
    let producer = spawn_producer(&song, &shared, open_tx, taps, event_tx, mode);

    // The pre-roll's standby black (#147 song-start hole): the SAME cached NV12
    // black as the idle fill.
    let black = output.standby_black_nv12(STANDBY_W, STANDBY_H);

    // #168 output-side split: the delivery runs on a dedicated thread fed by a
    // BOUNDED handoff, so the emit thread hands each boundary off in ~µs and
    // reads the output's snapshot for the heartbeat. #147 (design record 5845527884,
    // Approach 1 (a)): that thread is this PIPELINE's, spawned on the first
    // paced scope and alive until the pipeline ends. This song only ATTACHES a
    // feeder: its pacer continues right after the last boundary the output
    // serviced (the previous song, the idle fill, or the consumer's own fills
    // while this decoder opened), and dropping the feed hands the grid back to
    // the consumer, which services every boundary until the next scope attaches.
    let handoff = output.handoff(STANDBY_W, STANDBY_H);
    let feed = PacedFeed::attach(&handoff);
    if let Some(last) = feed.continue_after_100ns() {
        pacer.continue_grid_after(last);
    }
    let handoff_ref: &SharedHandoff = &handoff;
    // Heartbeat window baselines: the honest observed fps is the DELIVERY-side
    // frame count (frames the consumer handed to the program bus), not the emit count. The
    // thread's counters live for the pipeline, so start from where they are.
    let mut hb_prev_total: u64 = handoff_ref.submitted();
    let mut hb_prev_instant = Instant::now();

    let result: DecodeResult = 'song: {
        let mut sink = feed.sink();
        // #147 song-start pre-roll (ROZHODNUTÉ 5842127369): while the producer
        // opens the decoder and decodes the first frame, EVERY boundary still
        // carries the standby pair (black + one silent block) through this sink.
        // Only when the decoder has opened AND its first frame is buffered (or it
        // hit EOS / died) does `preroll` anchor the song's grid, so the first
        // frame lands on the very next boundary: no hole at idle→play,
        // stop→play or song end→next song. A failed open ends the pre-roll at
        // once. Commands queued meanwhile are serviced by the emit loop below.
        let mut gate = PrerollGate::pending();
        let resyncs_before = pacer.stats().resyncs;
        let opened = pacer.preroll(
            StandbyBlack {
                width: STANDBY_W,
                height: STANDBY_H,
                stride: STANDBY_W,
                video: &black,
            },
            &mut sink,
            || {
                gate.poll(
                    || match open_rx.try_recv() {
                        Ok(result) => Some(result),
                        Err(TryRecvError::Empty) => None,
                        Err(TryRecvError::Disconnected) => {
                            Some(Err("paced decode producer exited before open".to_string()))
                        }
                    },
                    || {
                        let primed = shared.is_primed() || producer.is_finished();
                        preroll_is_over(primed, start.1, !cmd_rx.is_empty())
                    },
                )
            },
            sleep_to_boundary,
        );
        // A resync while the pre-roll caught up means more than
        // GENLOCK_MAX_CATCHUP_INTERVALS boundaries sat between the output's last
        // serviced stamp and this pre-roll (a hung box — the paced output
        // services every boundary between scopes, #147): a real stamp hole.
        let gap_resyncs = pacer.stats().resyncs.saturating_sub(resyncs_before);
        if gap_resyncs > 0 {
            warn!(
                playlist_id,
                gap_resyncs, "paced: song change left > 8 boundaries unserviced (grid resync)"
            );
        }
        // #229: this Play's ONE answer, `Started` below or the failed open's
        // `Error` (sent by the caller). No command was read since the Play,
        // and the one `Error` after `Started` (an early end, #277) is marked
        // as no answer: the engine's `PlayAnswers` count relies on one answer
        // per Play, in order.
        let (duration_ms, source_fps, position_ms) = match opened {
            Ok(opened) => opened,
            // The producer is stopped + joined after the block.
            Err(msg) => break 'song DecodeResult::Error(msg),
        };
        // #376: an item that starts inside its file starts with no click.
        play_from(pacer, start.1, position_ms);
        // #289: one slot before the song's first pair leaves, as before;
        // the early-end check below then reads the producer at that instant.
        pacer.wait_one_slot_before_next(&mut sink, sleep_to_boundary);
        // #277: the video ended early before the song started (no picture
        // at all, the observed case): that failure is this Play's answer, as
        // a failed open's is.
        if let Some(reason) = shared.failure() {
            break 'song DecodeResult::Error(reason);
        }
        let started = PipelineEvent::Started {
            duration_ms,
            position_ms,
        };
        let _ = event_tx.send((playlist_id, started));

        // Emission is on the fixed integer grid (GENLOCK_GRID_FPS/1,
        // camera-box#1294 §2/§3). `preroll` anchored the grid.

        // Baseline for the per-song summary (#147 lane 3, change 4): the pacer's
        // counters accumulate across songs for the health doc, so the summary
        // reports this song's DELTAS from here.
        let summary_base = pacer.stats();
        let audio_base = pacer.audio_stats();
        let song_start = Instant::now();

        let mut last_decoded_ms: u64 = position_ms;
        let mut last_position_report = Instant::now();
        // #257: the decoder handed out the song's last audio sample (a seek
        // reads the audio again).
        let mut audio_ended = false;

        // The emit loop yields the song's outcome (the EOS audio tail already
        // left as a standby boundary's block, #147).
        'emit: loop {
            // 1. Commands between boundaries (non-blocking).
            match cmd_rx.try_recv() {
                Ok(PipelineCommand::Shutdown) => {
                    let base = (&summary_base, &pacer.stats());
                    log_song_summary(
                        pacer,
                        base,
                        &audio_base,
                        song_start,
                        playlist_id,
                        "shutdown",
                    );
                    break 'emit DecodeResult::Shutdown;
                }
                Ok(PipelineCommand::Stop) => {
                    let base = (&summary_base, &pacer.stats());
                    log_song_summary(pacer, base, &audio_base, song_start, playlist_id, "stop");
                    break 'emit DecodeResult::Stopped;
                }
                Ok(PipelineCommand::Play {
                    video,
                    audio,
                    start_position_ms,
                    part,
                    start_paused,
                }) => {
                    let base = (&summary_base, &pacer.stats());
                    log_song_summary(pacer, base, &audio_base, song_start, playlist_id, "next");
                    break 'emit DecodeResult::NewPlay {
                        video,
                        audio,
                        start: (start_position_ms, part),
                        start_paused,
                    };
                }
                Ok(PipelineCommand::Pause) => {
                    *paused = true;
                    let position_ms = pacer.shown_position_ms(last_decoded_ms);
                    let paused_on = PipelineEvent::PausedOn { position_ms };
                    let _ = event_tx.send((playlist_id, paused_on));
                    debug!(playlist_id, position_ms, "paced: paused");
                }
                Ok(PipelineCommand::Resume) => {
                    *paused = false;
                    // Flush the audio buffer + re-align the audio (#148): the pause
                    // backlog would otherwise overflow and leave audio
                    // seconds behind the video. The VIDEO anchor is left untouched —
                    // the frozen-standby held every boundary through the pause, so
                    // playback continues on the same wall grid.
                    pacer.audio_resume_reset();
                    debug!(
                        playlist_id,
                        "paced: resumed (audio buffer flushed, re-aligning)"
                    );
                }
                Ok(PipelineCommand::Seek { position_ms }) => {
                    // Route the seek to the producer: it flushes the queue and bumps
                    // the epoch so any in-flight pre-seek frame is dropped, then seeks
                    // the decoder and reports where the song plays on from (#217,
                    // `Seeked`). Re-anchor the grid to the seek instant.
                    shared.request_seek(position_ms);
                    play_from(pacer, start.1, position_ms);
                    last_decoded_ms = position_ms;
                    audio_ended = false;
                    // #147: the refill holds the pre-seek picture, never a hole.
                    pacer.anchor_seek();
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    let base = (&summary_base, &pacer.stats());
                    let reason = "disconnected";
                    log_song_summary(pacer, base, &audio_base, song_start, playlist_id, reason);
                    break 'emit DecodeResult::Shutdown;
                }
            }

            if *paused {
                // Fill EVERY grid boundary with the frozen last real frame so the
                // receiver stays `locked=` across a pause instead of dropping into
                // holes/underruns — one on-grid stamped frame per boundary via the
                // same Pacer sleep/emit machinery, handed off to the paced output,
                // with one silent audio block like a playing boundary (#147).
                // Commands are serviced at the loop top every iteration.
                pacer.hold_first(|| {
                    let (frame, decoded_ms, _) = shared.consumer_pop()?;
                    last_decoded_ms = decoded_ms;
                    Some(frame)
                });
                match pacer.service_standby(Standby::FrozenLast, &mut sink) {
                    ServiceOutcome::Wait { until_100ns } => sleep_to_boundary(pacer, until_100ns),
                    _ => pacer.tick_wall(),
                }
                if should_run_heartbeat(last_heartbeat.elapsed()) {
                    emit_heartbeat_paced(
                        handoff_ref,
                        event_tx,
                        playlist_id,
                        PlaybackStateLabel::Paused,
                        last_heartbeat,
                        consecutive_bad_polls,
                        // Report the flag + accumulated counters, not default (#147
                        // change 7): a paced pipeline is `enabled=true` while paused.
                        pacer.stats(),
                        pacer.audio_stats(),
                        source_fps,
                        &mut hb_prev_total,
                        &mut hb_prev_instant,
                    );
                }
                continue;
            }

            // 2. Pop the frame the producer has ALREADY decoded ahead for the NEXT
            //    boundary — NO decode on the emit thread (#147 box test 4 fix). An
            //    empty queue (producer stall) pulls None, so the pacer repeats the
            //    last frame (never a hole). `prepare` still applies the presentation
            //    rule (drop-older / park-future) and pushes the audio grid.
            let target = pacer.next_boundary_100ns();
            pacer.prepare(target, || match shared.consumer_pop() {
                Some((frame, decoded_ms, ended)) => {
                    last_decoded_ms = decoded_ms;
                    audio_ended |= ended;
                    Some(frame)
                }
                None => None,
            });
            // #257: every sample of the song's audio is in the grid now, so a
            // block cut short from here is the song's end, not an underrun.
            // Again after a Resume, whose flush clears it.
            if audio_ended {
                pacer.audio_source_ended();
            }

            // 3. Sleep to the boundary, then HAND OFF the pre-decoded frame to the
            //    paced output. `service` takes only the boundary audio chunk and
            //    the `HandoffSink` enqueues audio-before-video with the on-grid
            //    stamp — NO decode and NO blocking submit on this thread (#168).
            sleep_to_boundary(pacer, target);
            let outcome = pacer.service(|| None, &mut sink);

            match outcome {
                ServiceOutcome::Wait { until_100ns } => {
                    // A backward clock step re-latched the boundary; sleep to it.
                    sleep_to_boundary(pacer, until_100ns);
                }
                ServiceOutcome::Reanchored {
                    lag_slots,
                    until_100ns,
                } => {
                    // Playback fell irrecoverably behind (producer slower than the
                    // grid). The pacer re-anchored so the pre-decoded frame is due at
                    // `until_100ns`; sleep to it and continue (#147 lane 3, change 2).
                    warn!(playlist_id, lag_slots, "paced: lag exceeded — re-anchored");
                    sleep_to_boundary(pacer, until_100ns);
                }
                ServiceOutcome::Emitted | ServiceOutcome::Repeated | ServiceOutcome::Starved => {
                    pacer.tick_wall();

                    // One WARN per song when the audio buffer first overflows its 2 s
                    // cap (#148 rework, item 4) — kept in the pipeline layer so the
                    // buffer stays pure.
                    if pacer.audio_overflow_warn_needed() {
                        warn!(
                            playlist_id,
                            "paced: audio buffer overflowed its 2 s cap — dropping oldest audio"
                        );
                    }

                    if should_run_heartbeat(last_heartbeat.elapsed()) {
                        emit_heartbeat_paced(
                            handoff_ref,
                            event_tx,
                            playlist_id,
                            PlaybackStateLabel::Playing,
                            last_heartbeat,
                            consecutive_bad_polls,
                            pacer.stats(),
                            pacer.audio_stats(),
                            source_fps,
                            &mut hb_prev_total,
                            &mut hb_prev_instant,
                        );
                    }

                    if last_position_report.elapsed() >= Duration::from_millis(500) {
                        let _ = event_tx.send((
                            playlist_id,
                            PipelineEvent::Position {
                                position_ms: pacer.shown_position_ms(last_decoded_ms),
                                duration_ms,
                            },
                        ));
                        last_position_report = Instant::now();
                    }

                    // End the song when EITHER the producer drained normally (EOS +
                    // empty queue) with nothing parked in the pacer — the last frame
                    // has been shown — OR the producer thread has EXITED without
                    // signalling EOS (a panic after the open phase). The latter is
                    // symmetric with the open-phase liveness check (`open_rx` →
                    // Disconnected): `SharedQueue` is an Arc<Mutex>, not a channel, so
                    // a dead producer would otherwise leave `is_drained()` false
                    // forever and freeze the wall on a repeat with no auto-advance.
                    // Ending (not erroring) lets the playlist move to the next song —
                    // the resilient choice on a box with a driver-timeout history.
                    let producer_dead = producer.is_finished() && !shared.is_drained();
                    if (shared.is_drained() && !pacer.has_pending()) || producer_dead {
                        // #277: the video ended early after the song started.
                        if let Some(reason) = shared.failure() {
                            let base = (&summary_base, &audio_base);
                            break 'emit ended_early(pacer, base, song_start, playlist_id, &reason);
                        }
                        if producer_dead {
                            error!(
                                playlist_id,
                                "paced: decode producer exited without EOS — ending song"
                            );
                        } else {
                            info!(playlist_id, "paced: video decode complete");
                        }
                        // The audio still buffered plays out on standby pairs —
                        // the last frame held + one block each, never an
                        // audio-only send, so the receiver keeps one audio block
                        // per video boundary into the idle fill that follows
                        // (#147) — until none is left: audio is the master clock
                        // (#257). A song whose decoder never reached its audio's
                        // end counts one end underrun there.
                        // The pacing counters are read first, so the play-out's
                        // frozen repeats are not counted as the song's.
                        let reason = if producer_dead {
                            "producer-died"
                        } else {
                            "ended"
                        };
                        let pacing = pacer.stats();
                        pacer.play_out_audio(&mut sink, sleep_to_boundary);
                        let base = (&summary_base, &pacing);
                        log_song_summary(pacer, base, &audio_base, song_start, playlist_id, reason);
                        break 'emit DecodeResult::Ended;
                    }
                }
            }
        }
    };

    // Hand the grid back to the paced output FIRST (#147): from here its
    // consumer services every boundary (the held picture + silence) while the
    // producer's MF decoder is torn down and the next song opens — the window
    // that used to skip 1–3 slots. Nothing is joined: the consumer is the
    // pipeline's, alive across songs. #289: the pair the pacer committed
    // ahead leaves at its stamp first, so the consumer continues after it.
    feed.finish(pacer, sleep_to_boundary);

    // Stop the producer + join it so the decoder drops on its own STA thread
    // before this pipeline call returns (#147). A backpressured / post-EOS
    // producer wakes on the stop signal; a mid-decode producer sees stop on its
    // next push — so the join completes within ~one decode.
    shared.stop();
    let _ = producer.join();
    crate::playback::gpu_resident::song_ended(playlist_id); // #279 P3a
    result
}
