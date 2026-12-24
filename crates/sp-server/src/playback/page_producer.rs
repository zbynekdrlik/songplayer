//! #415: a web page as an item of a presentation, or a computer over NDI
//! (`ndi_item`: "page" below is that too). In place of the decoder,
//! this producer fills the paced loop's queue: one item per slot of the 30 fps
//! grid, the page's newest picture and 1/30 s of its sound. The queue takes the
//! next item only when the program took one, so the producer runs on the
//! program's clock.
//!
//! - **Sound** goes through the screen share's playout buffer and resampler
//!   ([`AudioStage`]), with a short buffer: it comes from this PC. The browser
//!   runs on another clock than the program. Then the page's own volume, then
//!   its playlist's (`playlist_fx`).
//! - **Picture:** each slot shows the newest one from as many slots ago as the
//!   sound is late, so a video's lips fit, and one more, in which [`Look`]
//!   reads it: a slow graphics card repeats a picture, it never makes a gap in
//!   the sound. That one is not taken off: the sound is about as long on its
//!   way from the host (`web_host_selftest` measures the two apart).
//! - **A page that is not there** never shows an error: the picture from before
//!   it stays (at most [`FIRST_WAIT`] without a word, then as the item's own),
//!   a page that was there keeps its last one. With no picture before it (the
//!   first item after nothing played) the program is black until the page is
//!   there. The operator reads the reason in the dashboard.
//! - A page has no end of its own: only the slideshow's time ends it.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use sp_core::audio_outputs::PROGRAM_RATE;
use sp_core::genlock::GENLOCK_GRID_FPS;
use sp_core::presentation_trim::Part;
use sp_decoder::DecodedAudioFrame;
use tracing::warn;

#[cfg(windows)]
use crate::playback::decode_thread::spawn_decode_thread;
use crate::playback::frame_buf::BlackNv12;
use crate::playback::paced_producer::{FromBlack, Held, QueuedFrame, reported_duration_ms};
use crate::playback::pacer::PacedFrame;
use crate::playback::pacer_queue::{ProducerAction, SharedQueue};
use crate::playback::page_pictures::Look;
#[cfg(windows)]
use crate::playback::page_pictures::Pictures;
use crate::playback::picture::Picture;
#[cfg(windows)]
use crate::playback::pipeline::PipelineEvent;
#[cfg(windows)]
use crate::playback::playlist_fx;
use crate::playback::playlist_fx::FxSlot;
use crate::playback::playlist_fx_dsp::FxProcessor;
use crate::playback::preview::preview_stream::DecodeTaps;
use crate::playback::vban_packet::{VBAN_BLOCK_SAMPLES, VBAN_CHANNELS};
use crate::presentation::convert::STILL_MS;
use crate::screen_share::audio_stage::{AudioStage, StageState};
use crate::screen_share::playout::Playout;
use crate::web_host::feed::Feed;
use sp_core::audio_fx::PlaylistFx;

/// Items ready ahead: enough for a late graphics card, little delay.
pub const PAGE_QUEUE_BOUND: usize = 3;
/// How long a switch waits for the page's first picture. It holds the picture
/// before it meanwhile, as for any item.
pub const FIRST_WAIT: Duration = Duration::from_secs(3);
/// The sound's buffer, s: ten of the browser's 10 ms blocks.
pub const SOUND_TARGET_S: f64 = 0.1;
/// No sound for this many slots (0.3 s): the page is silent, no stall. Its
/// next sound starts with the short buffer again.
const QUIET_SLOTS: u64 = 9;
/// The producer stood still for this long (a pause): the sound buffered since
/// is old.
const GAP: Duration = Duration::from_millis(250);
/// Pictures kept for the lips, at most: as many slots as [`SOUND_MOST_S`].
const LINE_MAX: usize = 15;
/// The most the sound's buffer grows to, s: the pictures wait no longer.
const SOUND_MOST_S: f64 = 0.5;
/// How often a waiting producer looks for the first picture or a command.
const POLL: Duration = Duration::from_millis(5);
/// Black, before any picture.
const BLACK: (u32, u32) = (1920, 1080);

const FPS: u64 = GENLOCK_GRID_FPS as u64;

/// A page to play: `Media::Page` carries it to the pipeline.
#[derive(Clone)]
pub struct PageInput {
    pub feed: Arc<Feed>,
    pub start_ms: u64,
    pub part: Part,
    /// How long the item fades in from black (`Pacer::arm_switch`).
    pub from_black_ms: u64,
    /// The picture before it (`Pacer::kept_picture`).
    pub kept: Option<Held>,
}

/// The page's sound on the program's clock.
struct PageSound {
    stage: AudioStage,
    playout: Playout,
    epoch: u64,
    /// The slot sound came last at.
    heard: u64,
    /// Nothing came since the last start.
    fresh: bool,
    gain_db: f64,
    gain: FxProcessor,
    slot: Arc<FxSlot>,
    generation: u64,
    fx: FxProcessor,
}

fn volume(gain_db: f64) -> PlaylistFx {
    PlaylistFx {
        gain_db,
        eq: Vec::new(),
    }
}

impl PageSound {
    fn new(feed: &Feed, slot: Arc<FxSlot>) -> Self {
        let channels = VBAN_CHANNELS as u16;
        let gain_db = feed.gain_db();
        let (generation, fx) = slot.read();
        let mut sound = Self {
            stage: AudioStage::new(),
            playout: Playout::new(PROGRAM_RATE),
            epoch: 0,
            heard: 0,
            fresh: true,
            gain_db,
            gain: FxProcessor::new(&volume(gain_db), PROGRAM_RATE, channels),
            slot,
            generation,
            fx: FxProcessor::new(&fx, PROGRAM_RATE, channels),
        };
        sound.restart();
        sound
    }

    /// From an empty, short buffer. What still plays fades out.
    fn restart(&mut self) {
        self.epoch += 1;
        self.playout = Playout::with_epoch(PROGRAM_RATE, self.epoch);
        if let Err(e) = self
            .stage
            .start_at(PROGRAM_RATE, self.epoch, SOUND_TARGET_S, SOUND_MOST_S)
        {
            warn!(%e, "web page: its sound could not start - it stays silent");
        }
        self.fresh = true;
    }

    /// The sound of slot `n`, with what came from the page since the last one.
    fn block(&mut self, n: u64, feed: &Feed) -> Vec<f32> {
        let came = feed.take_sound();
        if feed.is_open() {
            for (at_100ns, samples) in &came {
                self.playout.push(at_100ns / 10, samples);
                self.heard = n;
                self.fresh = false;
            }
        }
        if !self.fresh
            && n - self.heard > QUIET_SLOTS
            && !matches!(self.stage.state(), StageState::Playing)
        {
            self.restart();
        }
        let now_s = n as f64 / FPS as f64;
        let mut out = self.stage.step(now_s, &mut self.playout).samples.to_vec();
        let gain_db = feed.gain_db();
        if gain_db != self.gain_db {
            self.gain_db = gain_db;
            self.gain.update(&volume(gain_db));
        }
        self.gain.process(&mut out);
        if self.slot.generation() != self.generation {
            let (generation, fx) = self.slot.read();
            self.generation = generation;
            self.fx.update(&fx);
        }
        self.fx.process(&mut out);
        out
    }

    /// How late the sound leaves, in slots. The buffer's depth counts the
    /// newest slot's sound too, and the stage holds one block back: the two
    /// cancel out.
    fn late_slots(&self) -> f64 {
        self.stage.target_s() * FPS as f64
    }
}

/// How many slots the pictures wait in the line while the sound is `late`
/// slots late; `line`: how many now, kept while it nearly fits.
fn line_slots(late: f64, line: usize) -> usize {
    if (late - line as f64).abs() <= 0.75 {
        return line;
    }
    (late.round() as usize).min(LINE_MAX)
}

/// A black picture.
pub(super) fn black() -> Held {
    let (width, height) = BLACK;
    Held {
        width,
        height,
        stride: width,
        video: Picture::Cpu(BlackNv12::default().get(width, height)),
    }
}

/// See the module doc.
pub struct PageProducer<L> {
    input: PageInput,
    pictures: L,
    taps: DecodeTaps,
    sound: PageSound,
    /// The page's pictures of the last slots, the oldest first.
    line: VecDeque<Held>,
    /// How many slots the pictures wait in it.
    wait: usize,
    from_black: Option<FromBlack>,
    /// Slots since the producer began (the sound's clock).
    slots: u64,
    /// Slots since the item's start or the last seek, and that one's position.
    since: u64,
    base_ms: u64,
    epoch: u64,
    made_at: Option<Instant>,
}

impl<L: Look> PageProducer<L> {
    pub fn new(input: PageInput, pictures: L, slot: Arc<FxSlot>, taps: DecodeTaps) -> Self {
        // Heard by nobody before the item.
        input.feed.take_sound();
        let sound = PageSound::new(&input.feed, slot);
        Self {
            wait: line_slots(sound.late_slots(), 0),
            sound,
            pictures,
            taps,
            line: VecDeque::new(),
            from_black: FromBlack::new(input.start_ms, input.from_black_ms),
            slots: 0,
            since: 0,
            base_ms: input.start_ms,
            epoch: 0,
            made_at: None,
            input,
        }
    }

    /// Whether the page gave a picture.
    pub fn look(&mut self) -> bool {
        self.pictures.newest().is_some()
    }

    /// The picture for this slot: the page's from as many slots ago as the
    /// sound is late, or what stands until it has one.
    fn picture(&mut self) -> Held {
        self.wait = line_slots(self.sound.late_slots(), self.wait);
        self.line.extend(self.pictures.newest());
        while self.line.len() > self.wait + 1 {
            self.line.pop_front();
        }
        if let Some(first) = self.line.front() {
            // Not needed any more, and it can hold a picture on the card.
            self.input.kept = None;
            return first.clone();
        }
        self.input.kept.get_or_insert_with(black).clone()
    }

    /// Where the item is, ms.
    pub fn position_ms(&self) -> u64 {
        self.base_ms + self.since * 1000 / FPS
    }

    /// The item's end: the slideshow's time. A page that waits for the next
    /// tap has none.
    fn end_ms(&self) -> Option<u64> {
        self.input.part.trim.end_ms.filter(|end| *end < STILL_MS)
    }

    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    /// The next item for the queue at `now`; `None` at the item's end.
    pub fn next_item(&mut self, now: Instant) -> Option<QueuedFrame> {
        let at_ms = self.position_ms();
        if self.end_ms().is_some_and(|end| at_ms >= end) {
            return None;
        }
        if self.made_at.is_some_and(|made| now - made > GAP) {
            self.input.feed.take_sound();
            self.sound.restart();
        }
        self.made_at = Some(now);
        let held = self.picture();
        let samples = self.sound.block(self.slots, &self.input.feed);
        // The page is at full gain but for a fade in from black.
        let gain = self.from_black.map_or(1.0, |f| f.gain(at_ms));
        let video = held.at_gain(gain);
        debug_assert_eq!(samples.len(), VBAN_BLOCK_SAMPLES);
        let audio = [DecodedAudioFrame {
            data: samples,
            channels: VBAN_CHANNELS as u32,
            sample_rate: PROGRAM_RATE,
            timestamp_ms: at_ms,
        }];
        match &video {
            Picture::Cpu(nv12) => {
                self.taps
                    .offer_picture(held.width, held.height, held.stride, nv12, &audio);
            }
            // Only the picture before the page can lie on the card.
            Picture::Gpu(_) => self.taps.offer_audio(&audio),
        }
        let [DecodedAudioFrame { data, .. }] = audio;
        let frame = PacedFrame {
            pts_ns: (self.since * 1_000_000_000 / FPS) as i64,
            width: held.width,
            height: held.height,
            stride: held.stride,
            video,
            audio: vec![sp_ndi::AudioFrame {
                timecode_100ns: Some((self.since * 10_000_000 / FPS) as i64),
                data,
                channels: VBAN_CHANNELS as u32,
                sample_rate: PROGRAM_RATE,
            }],
        };
        self.slots += 1;
        self.since += 1;
        Some((frame, at_ms, false))
    }

    /// The item goes on from `position_ms`: only its time moves, the page is
    /// where it is.
    pub fn seek(&mut self, position_ms: u64, epoch: u64) {
        (self.base_ms, self.since, self.epoch) = (position_ms, 0, epoch);
        self.from_black = None;
    }
}

/// What the paced loop waits for: `(duration, fps, start)` in ms.
type Opened = Result<(u64, f32, u64), String>;

/// Start the producer thread of a page of `playlist_id`, as
/// `pipeline_paced::spawn_producer` starts a song's.
#[cfg(windows)]
#[cfg_attr(test, mutants::skip)] // Windows only
pub(crate) fn spawn_page(
    page: PageInput,
    queue: &Arc<SharedQueue<QueuedFrame>>,
    open_tx: crossbeam_channel::Sender<Opened>,
    taps: &DecodeTaps,
    event_tx: &tokio::sync::mpsc::UnboundedSender<(i64, PipelineEvent)>,
    playlist_id: i64,
    pictures: impl FnOnce(&PageInput) -> Pictures + Send + 'static,
) -> std::thread::JoinHandle<()> {
    let (queue, taps, event_tx) = (queue.clone(), taps.clone(), event_tx.clone());
    let slot = playlist_fx::global().slot(playlist_id);
    spawn_decode_thread(format!("paced-page-{playlist_id}"), move || {
        let pictures = pictures(&page);
        let page = PageProducer::new(page, pictures, slot, taps);
        run(page, &queue, &open_tx, FIRST_WAIT, |position_ms| {
            let _ = event_tx.send((playlist_id, PipelineEvent::Seeked { position_ms }));
        });
    })
    .expect("spawn paced page producer thread")
}

/// Fill `queue` with the page until it is stopped (the producer thread's
/// body). It waits `first_wait` for the first picture. `seeked` reports where a seek goes on from.
pub fn run<L: Look>(
    mut page: PageProducer<L>,
    queue: &SharedQueue<QueuedFrame>,
    open_tx: &crossbeam_channel::Sender<Opened>,
    first_wait: Duration,
    mut seeked: impl FnMut(u64),
) {
    let duration_ms = reported_duration_ms(0, &page.input.part);
    let opened = (duration_ms, FPS as f32, page.input.start_ms);
    if open_tx.send(Ok(opened)).is_err() {
        return; // the emit thread is already gone
    }
    let given_up = crossbeam_channel::after(first_wait);
    while !page.look() && given_up.is_empty() {
        match queue.producer_look().action {
            ProducerAction::Continue => std::thread::sleep(POLL),
            ProducerAction::Seek { position_ms, epoch } => {
                page.seek(position_ms, epoch);
                seeked(position_ms);
                break;
            }
            ProducerAction::Stop => return,
        }
    }
    // It would start at once and run dry while the queue fills.
    page.input.feed.take_sound();
    loop {
        let action = match page.next_item(Instant::now()) {
            Some(item) => queue.producer_push(item, page.epoch()),
            None => {
                queue.producer_eos();
                queue.wait_after_eos()
            }
        };
        match action {
            ProducerAction::Continue => {}
            ProducerAction::Seek { position_ms, epoch } => {
                page.seek(position_ms, epoch);
                seeked(position_ms);
            }
            ProducerAction::Stop => return,
        }
    }
}

#[cfg(test)]
#[cfg(not(windows))]
#[path = "page_producer_tests.rs"]
mod tests;
