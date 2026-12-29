//! #360: a notebook's screen / tab / window with its sound as the program
//! source `-3` "Zdieľanie NB" (design #360 comment 7487172530, ROZHODNUTÉ
//! 7562879215).
//!
//! The notebook's Chrome captures (`getDisplayMedia`), encodes the picture
//! as H.264 (WebCodecs) and sends it with its sound as raw PCM over ONE
//! WebSocket, `GET /api/v1/share/ws` (the dashboard's own public path:
//! Cloudflare Tunnel + Access). TCP: a network hiccup is a DELAY the playout
//! buffer absorbs, never a sample lost on the way. On this side:
//!
//! - [`session`]: the socket's messages (`sp_core::screen_share` wire) →
//!   the shared state; one sharer at a time (a second is refused, counted);
//! - [`playout`] + [`audio_stage`]: the sound on the program clock through
//!   one drifting sinc stage and dstack's servo (no skip, no insert);
//! - [`video`] + [`decode`]: the access units, decoded just ahead on the
//!   `share-decode` thread (Media Foundation's H.264 decoder), placed
//!   against the sound they were captured with;
//! - [`input`]: the grid thread `share-input` (one pair per boundary)
//!   that owns `-3`'s boundaries on the program bus — its standby black +
//!   silence while nobody shares, so a cut never fills.
//!
//! [`ShareShared`] is what the session, both threads and the API share
//! (`ProgramBus::share()`). Its locks are held for µs, the playout buffer's
//! for one block's conversion (the input thread makes the block under it; the
//! session's push waits for it, never the other way for longer than a copy).

pub mod airplay;
pub mod audio_stage;
pub mod cast;
#[cfg(windows)]
mod child_win;
pub mod decode;
pub mod input;
pub mod phone;
pub mod playout;
pub mod session;
pub mod supervisor;
pub mod video;

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

use sp_core::config::{PROGRAM_SHARE_ID, PROGRAM_SHARE_LABEL};
use sp_core::screen_share::{AUDIO_CHANNELS, Hello, STATE_IDLE, STATE_PLAYING, ShareStatus};
use tracing::warn;

use self::playout::Playout;
use self::video::{ArrivalClock, VideoQueue};

/// The rate a buffer is made at before a session names its own.
pub const DEFAULT_RATE: u32 = 48_000;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// The session on now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionInfo {
    /// Counts sessions: a stale session's late frames are refused by it.
    pub generation: u64,
    pub name: String,
    /// The sound's rate (`None`: no sound).
    pub audio_rate: Option<u32>,
    /// Counts buffers: a new one per session and sound rate
    /// ([`Playout::epoch`]).
    pub epoch: u64,
    /// #360: how the sharer's socket came (the tunnel starts deeper).
    pub path: audio_stage::SharePath,
}

/// What the input thread reports each boundary.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InputFigures {
    pub state: &'static str,
    pub target_ms: f64,
    pub ppm: f64,
    pub rate_ppm: f64,
    pub locked: bool,
    pub underruns: u64,
    pub skips: u64,
    pub shown: u64,
    pub boundaries: u64,
    pub resyncs: u64,
}

/// What the decode thread reports.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DecodeFigures {
    pub pictures: u64,
    pub decode_errors: u64,
    pub video_size: Option<(u32, u32)>,
}

#[derive(Debug, Default)]
struct SessionCounts {
    sessions: u64,
    refused: u64,
    /// Times filled silence was already played when its late sound came.
    late_sound: u64,
    /// Frames of sound received, of silence filled in (less what was taken
    /// back), and dropped by a full buffer.
    sound_frames: u64,
    filled_frames: u64,
    overflow_frames: u64,
    /// Times a sharer broke its sound off ([`ShareShared::note_sound_break`]),
    /// and the further breaks inside [`SOUND_BREAK_GAP_US`] of the last one.
    sound_breaks: u64,
    sound_breaks_suppressed: u64,
    /// The session's last counted break, µs.
    last_break_us: Option<i64>,
    /// Arrival instants (µs) of the last second's pictures.
    arrivals: VecDeque<i64>,
}

/// See the module doc.
pub struct ShareShared {
    session: Mutex<Option<SessionInfo>>,
    generation: AtomicU64,
    epoch: AtomicU64,
    sockets: AtomicUsize,
    playout: Mutex<Playout>,
    video: Mutex<VideoQueue>,
    video_ready: Condvar,
    arrival: Mutex<ArrivalClock>,
    counts: Mutex<SessionCounts>,
    input: Mutex<InputFigures>,
    decode: Mutex<DecodeFigures>,
    running: AtomicBool,
    stop: AtomicBool,
    /// #364: the AirPlay receiver's last status.
    airplay: Mutex<Option<sp_core::screen_share_airplay::AirplayStatus>>,
    /// #429: the Miracast receiver's last status.
    cast: Mutex<Option<sp_core::screen_share_cast::CastStatus>>,
}

impl Default for ShareShared {
    fn default() -> Self {
        Self {
            session: Mutex::new(None),
            generation: AtomicU64::new(0),
            epoch: AtomicU64::new(0),
            sockets: AtomicUsize::new(0),
            playout: Mutex::new(Playout::new(DEFAULT_RATE)),
            video: Mutex::new(VideoQueue::new(0)),
            video_ready: Condvar::new(),
            arrival: Mutex::new(ArrivalClock::default()),
            counts: Mutex::new(SessionCounts::default()),
            input: Mutex::new(InputFigures {
                state: STATE_IDLE,
                ..InputFigures::default()
            }),
            decode: Mutex::new(DecodeFigures::default()),
            running: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            airplay: Mutex::new(None),
            cast: Mutex::new(None),
        }
    }
}

/// The least time between two counted sound breaks of a session, µs: the
/// page's own break lasts at least 250 ms (`SOUND_BREAK_MS`).
pub const SOUND_BREAK_GAP_US: i64 = 250_000;

/// Share sockets open at once (the sharer, others trying, half-open ones).
pub const MAX_SOCKETS: usize = 8;

/// One open share socket's place ([`ShareShared::open_socket`]).
pub struct SocketSeat(Arc<ShareShared>);

impl Drop for SocketSeat {
    fn drop(&mut self) {
        self.0.sockets.fetch_sub(1, Ordering::SeqCst);
    }
}

impl ShareShared {
    /// A place for one more share socket, at most [`MAX_SOCKETS`].
    pub fn open_socket(self: &Arc<Self>) -> Option<SocketSeat> {
        let seat = SocketSeat(self.clone());
        (self.sockets.fetch_add(1, Ordering::SeqCst) < MAX_SOCKETS).then_some(seat)
    }

    fn next_epoch(&self) -> u64 {
        self.epoch.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// A LAN session for `hello` (the tests' shorthand for
    /// [`ShareShared::claim_on`]).
    #[cfg(test)]
    pub fn claim(&self, hello: &Hello) -> Result<u64, String> {
        self.claim_on(hello, audio_stage::SharePath::Lan)
    }

    /// Start a session for `hello` whose socket came by `path` (#360):
    /// `Ok(generation)`, or `Err(the sharer's name)` while another one shares
    /// (counted as refused). A new session starts with an empty buffer and
    /// picture queue.
    pub fn claim_on(&self, hello: &Hello, path: audio_stage::SharePath) -> Result<u64, String> {
        let mut session = lock(&self.session);
        if let Some(on) = session.as_ref() {
            lock(&self.counts).refused += 1;
            return Err(on.name.clone());
        }
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let rate = hello.audio.map(|a| a.rate);
        let epoch = self.next_epoch();
        *lock(&self.playout) = Playout::with_epoch(rate.unwrap_or(DEFAULT_RATE), epoch);
        *lock(&self.video) = VideoQueue::new(generation);
        *lock(&self.arrival) = ArrivalClock::default();
        {
            let mut counts = lock(&self.counts);
            counts.sessions += 1;
            counts.last_break_us = None;
            counts.arrivals.clear();
        }
        *session = Some(SessionInfo {
            generation,
            name: hello.name.clone(),
            audio_rate: rate,
            epoch,
            path,
        });
        Ok(generation)
    }

    /// End session `generation` (a later one is left alone). Its queued
    /// pictures go.
    pub fn release(&self, generation: u64) {
        let mut session = lock(&self.session);
        if session.as_ref().is_some_and(|s| s.generation == generation) {
            *session = None;
            *lock(&self.video) = VideoQueue::new(0);
            self.video_ready.notify_all();
        }
    }

    /// The session on now.
    pub fn session(&self) -> Option<SessionInfo> {
        lock(&self.session).clone()
    }

    fn is_current(&self, generation: u64) -> bool {
        lock(&self.session)
            .as_ref()
            .is_some_and(|s| s.generation == generation)
    }

    /// Session `generation`'s sound chunk (interleaved stereo `f32`). A
    /// stale session's is dropped (`false`).
    pub fn push_audio(&self, generation: u64, ts_us: i64, samples: &[f32]) -> bool {
        if !self.is_current(generation) {
            return false;
        }
        let over = self.push_into(|p| p.push(ts_us, samples));
        let mut c = lock(&self.counts);
        c.sound_frames += (samples.len() / AUDIO_CHANNELS) as u64;
        c.overflow_frames += over;
        true
    }

    /// Push into the buffer; the frames a full one dropped for it (the
    /// sender ran seconds ahead: a loss, WARNed).
    fn push_into(&self, push: impl FnOnce(&mut Playout)) -> u64 {
        let over = {
            let mut playout = lock(&self.playout);
            let before = playout.overflow_frames();
            push(&mut playout);
            playout.overflow_frames() - before
        };
        if over > 0 {
            warn!(
                frames = over,
                "screen share: the full buffer dropped its oldest sound"
            );
        }
        over
    }

    /// Session `generation`'s sound was cut between what is buffered and
    /// its next chunk (an overlap dropped): faded across (`Playout::splice`).
    pub fn splice_audio(&self, generation: u64) -> bool {
        if !self.is_current(generation) {
            return false;
        }
        lock(&self.playout).splice();
        true
    }

    /// Session `generation`'s filled silence (a quiet capture).
    pub fn push_silence(&self, generation: u64, ts_us: i64, frames: u32) -> bool {
        if !self.is_current(generation) {
            return false;
        }
        let over = self.push_into(|p| p.push_silence(ts_us, frames as usize));
        let mut c = lock(&self.counts);
        c.filled_frames += u64::from(frames);
        c.overflow_frames += over;
        true
    }

    /// Session `generation` takes filled silence back: its sound was late.
    /// What was already played stood inside the sound, an audible gap: it is
    /// counted with the underruns.
    pub fn take_back_silence(&self, generation: u64, frames: u32) -> bool {
        if !self.is_current(generation) {
            return false;
        }
        let gone = lock(&self.playout).take_back(frames as usize);
        let mut c = lock(&self.counts);
        c.filled_frames = c.filled_frames.saturating_sub(gone as u64);
        if gone < frames as usize {
            c.late_sound += 1;
            warn!(
                filled = frames,
                taken_back = gone,
                "screen share: late sound — its filled silence was already played"
            );
        }
        true
    }

    /// Session `generation`'s sharer breaks its sound off at `arrival_us`: its
    /// link carries less than the sound, so silence comes for a while. An
    /// audible loss: counted and WARNed, at most one per
    /// [`SOUND_BREAK_GAP_US`] (the page's own break lasts at least that long,
    /// so more come only from a broken or hostile page; those are counted in
    /// `sound_breaks_suppressed`). `false`: a stale session's, or suppressed.
    pub fn note_sound_break(&self, generation: u64, arrival_us: i64) -> bool {
        if !self.is_current(generation) {
            return false;
        }
        let mut c = lock(&self.counts);
        if c.last_break_us
            .is_some_and(|t| arrival_us - t < SOUND_BREAK_GAP_US)
        {
            c.sound_breaks_suppressed += 1;
            return false;
        }
        c.last_break_us = Some(arrival_us);
        c.sound_breaks += 1;
        drop(c);
        warn!("screen share: the sharer broke its sound off — its link is too slow for it");
        true
    }

    /// Session `generation`'s sound runs at `rate` from now on: a fresh
    /// buffer at it (the input restarts its sound stage, the picture stays).
    /// The same rate changes nothing.
    pub fn set_audio_rate(&self, generation: u64, rate: u32) -> bool {
        let mut session = lock(&self.session);
        let Some(s) = session.as_mut().filter(|s| s.generation == generation) else {
            return false;
        };
        if s.audio_rate != Some(rate) {
            s.audio_rate = Some(rate);
            s.epoch = self.next_epoch();
            *lock(&self.playout) = Playout::with_epoch(rate, s.epoch);
        }
        true
    }

    /// Session `generation`'s access unit, arrived at `arrival_us`. A stale
    /// session's is dropped (`false`).
    pub fn push_video(&self, generation: u64, au: video::AccessUnit, arrival_us: i64) -> bool {
        // The queue's own generation, under its lock: a session released and
        // another claimed after a session check would let this unit into the
        // new session's queue.
        let mut video = lock(&self.video);
        if video.generation() != generation {
            return false;
        }
        lock(&self.arrival).note(arrival_us, au.ts_us);
        {
            let mut counts = lock(&self.counts);
            counts.arrivals.push_back(arrival_us);
            while counts
                .arrivals
                .front()
                .is_some_and(|&a| arrival_us - a >= 1_000_000)
            {
                counts.arrivals.pop_front();
            }
        }
        video.push(au);
        drop(video);
        self.video_ready.notify_all();
        true
    }

    /// Session `generation`'s pictures lost a unit, or a new stream began:
    /// its queue waits for the next key unit. A stale session's is dropped
    /// (`false`).
    pub fn video_gap(&self, generation: u64) -> bool {
        // checked under the queue's lock, as `push_video`
        let mut video = lock(&self.video);
        if video.generation() != generation {
            return false;
        }
        video.gap();
        true
    }

    /// The playout buffer (the input thread's step).
    pub fn playout(&self) -> MutexGuard<'_, Playout> {
        lock(&self.playout)
    }

    /// The picture queue.
    pub fn video(&self) -> MutexGuard<'_, VideoQueue> {
        lock(&self.video)
    }

    /// Wait at most `timeout` for a unit to decode (the decode thread).
    pub fn wait_for_unit(&self, timeout: std::time::Duration) -> Option<(u64, video::AccessUnit)> {
        let mut video = lock(&self.video);
        if let Some(au) = video.next_to_decode() {
            return Some(au);
        }
        video = self
            .video_ready
            .wait_timeout(video, timeout)
            .map(|(g, _)| g)
            .unwrap_or_else(|p| p.into_inner().0);
        video.next_to_decode()
    }

    /// Wake the decode thread (a picture was taken, so it may decode on).
    pub fn wake_decoder(&self) {
        self.video_ready.notify_all();
    }

    /// The capture stamp due at `now_us` for a share with no sound.
    pub fn arrival_play_ts(&self, now_us: i64, delay_us: i64) -> Option<i64> {
        lock(&self.arrival).play_ts_us(now_us, delay_us)
    }

    pub fn set_input(&self, figures: InputFigures) {
        *lock(&self.input) = figures;
    }

    /// The decode thread's figures (updated in place).
    pub fn decode_figures(&self) -> MutexGuard<'_, DecodeFigures> {
        lock(&self.decode)
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        self.video_ready.notify_all();
    }

    pub fn is_stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    pub fn set_running(&self, running: bool) {
        self.running.store(running, Ordering::SeqCst);
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    /// #429: the Miracast receiver's status, as its task last made it.
    pub fn set_cast(&self, status: sp_core::screen_share_cast::CastStatus) {
        *lock(&self.cast) = Some(status);
    }

    /// #364: the AirPlay receiver's status, as its task last made it.
    pub fn set_airplay(&self, status: sp_core::screen_share_airplay::AirplayStatus) {
        *lock(&self.airplay) = Some(status);
    }

    /// `share` on `GET /api/v1/program`.
    pub fn status(&self) -> ShareStatus {
        let session = self.session();
        let input = lock(&self.input).clone();
        let decode = lock(&self.decode).clone();
        let (buffer_ms, rate) = {
            let p = lock(&self.playout);
            (p.depth_s() * 1000.0, p.rate())
        };
        let video = lock(&self.video);
        let c = lock(&self.counts);
        let connected = session.is_some();
        let has_audio = session.as_ref().is_some_and(|s| s.audio_rate.is_some());
        // A share with no sound plays as soon as it is connected.
        let state = match &session {
            None => STATE_IDLE,
            Some(_) if !has_audio => STATE_PLAYING,
            Some(_) => input.state,
        };
        ShareStatus {
            id: PROGRAM_SHARE_ID,
            label: PROGRAM_SHARE_LABEL.to_string(),
            state: state.to_string(),
            connected,
            sharer: session.as_ref().map(|s| s.name.clone()),
            has_audio,
            audio_rate: if has_audio { rate } else { 0 },
            buffer_ms: if has_audio { buffer_ms } else { 0.0 },
            target_ms: input.target_ms,
            ppm: input.ppm,
            rate_ppm: input.rate_ppm,
            locked: input.locked,
            underruns: input.underruns + c.late_sound,
            skips: input.skips,
            overflow_frames: c.overflow_frames,
            sound_frames: c.sound_frames,
            filled_frames: c.filled_frames,
            decode_errors: decode.decode_errors,
            video_dropped: video.dropped(),
            needs_key: video.needs_key(),
            keys_done: video.keys_done(),
            sound_breaks: c.sound_breaks,
            sound_breaks_suppressed: c.sound_breaks_suppressed,
            fps_in: if connected {
                c.arrivals.len() as f64
            } else {
                0.0
            },
            pictures: decode.pictures,
            shown: input.shown,
            video_size: decode.video_size.map(|(w, h)| format!("{w}x{h}")),
            sessions: c.sessions,
            refused: c.refused,
            boundaries: input.boundaries,
            resyncs: input.resyncs,
            tunnel: session
                .as_ref()
                .is_some_and(|s| s.path == audio_stage::SharePath::Tunnel),
            airplay: lock(&self.airplay).clone(),
            cast: lock(&self.cast).clone(),
        }
    }
}

#[cfg(test)]
#[path = "mod_tests.rs"]
pub(crate) mod tests;
