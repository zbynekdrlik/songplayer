//! #415: a computer that sends NDI, as an item of a presentation. The item's
//! producer is the web page's (`page_producer`): this module gives it the
//! pictures ([`Pictures`]) and puts the sound into its [`Feed`].
//!
//! - **One thread per item that plays** owns the receiver and its FrameSync
//!   and makes every SDK call. A create or a destroy blocks it for about half a
//!   second; the producer never waits, the picture before stands.
//! - **Picture:** each ask of the producer (one a slot) captures the newest
//!   one, cuts it (`NdiItem::window`) and converts it. The same one again is
//!   not converted twice.
//! - **Sound:** at each ask as much as passed since the last one, so an ask the
//!   thread missed leaves no gap. The picture goes out first: the producer
//!   takes both at its next slot.
//! - **The computer is away:** its last picture stays. The operator reads it in
//!   the dashboard ([`LiveNdi::shows`]).
//! - **The computer is listed on the Dante network:** nothing is received from
//!   it while it is (the owner's ruling on #357; the SDK takes a source by its
//!   name alone, so an address cannot be chosen).
//! - **The NDI runtime moves** (#357): the receiver and its backend are let go
//!   and made again on the new span. A paused item asks for nothing, so the
//!   thread looks by itself too ([`REST`]), or it would hold the old runtime
//!   and `SP-program` with it. After [`LET_GO`] it disconnects.
//! - An item that names a VBAN stream takes its sound from there (`vban_in`),
//!   NDI's is not read. Without an NDI source it is that sound over black.
//! - Or from what arrives on the Dante device (`dante_in`, #449), likewise.
//! - A change of the settings is taken at the next ask ([`LiveNdi::set`]).

use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use sp_core::fit::Place;
use sp_core::ndi_item::{NdiItem, Shows, Window};
use sp_decoder::frame_pool;
use sp_ndi::receive::{
    FOURCC_UYVA, FOURCC_UYVY, FRAME_FORMAT_TYPE_INTERLEAVED, FRAME_FORMAT_TYPE_PROGRESSIVE,
};
use sp_ndi::{CapturedVideo, NdiFrameSync, NdiReceiveBackend};
use tracing::{info, warn};

use crate::playback::dante_in::{self, Listening};
use crate::playback::frame_buf::SharedFrame;
use crate::playback::ndi_discover::NdiDiscover;
use crate::playback::ndi_runtime::holders::{self, InputFollow};
use crate::playback::ndi_runtime::run::NdiShared;
use crate::playback::paced_producer::Held;
use crate::playback::page_pictures::{Ask, Pictures, Shared};
use crate::playback::page_producer::black;
use crate::playback::picture::Picture;
use crate::playback::uyvy::uyvy_to_nv12;
use crate::playback::vban_in::{Coming, VbanIn};
use crate::playback::vban_packet::{VBAN_CHANNELS, VBAN_SAMPLE_RATE_HZ};
use crate::web_host::feed::Feed;

/// The receiver's own name, as the computer sees it.
const RECV_NAME: &str = "SongPlayer";
/// A receiver that could not be made is tried again after this.
const RETRY: Duration = Duration::from_secs(5);
/// So often the thread looks at the NDI runtime while nothing is asked.
const REST: Duration = Duration::from_millis(250);
/// An item nobody asked for so long is paused: its receiver goes.
const LET_GO: Duration = Duration::from_secs(1);
/// The most sound taken at once, frames (0.1 s); what is older is lost.
const SOUND_MOST: i64 = VBAN_SAMPLE_RATE_HZ / 10;

/// One play of an NDI input, shared by its thread, the engine and the API.
pub struct LiveNdi {
    pub item_id: i64,
    ndi: Option<Arc<NdiShared>>,
    feed: Arc<Feed>,
    now: Mutex<(NdiItem, Shows)>,
    /// The VBAN sound that came.
    vban: Mutex<Coming>,
    /// Where the sources are listed.
    listed: Option<Arc<NdiDiscover>>,
}

impl LiveNdi {
    /// Item `item_id` with `settings`, received through `ndi` (`None`: this
    /// server has no NDI, nothing comes).
    pub fn new(item_id: i64, settings: NdiItem, ndi: Option<Arc<NdiShared>>) -> Self {
        let feed = Arc::<Feed>::default();
        feed.set_gain(settings.gain_db);
        feed.open();
        Self {
            item_id,
            ndi,
            feed,
            now: Mutex::new((settings, Shows::Waiting)),
            vban: Mutex::default(),
            listed: None,
        }
    }

    /// Nothing is received from a source `listed` on the Dante network.
    pub fn listed_by(mut self, listed: Option<Arc<NdiDiscover>>) -> Self {
        self.listed = listed;
        self
    }

    fn with<T>(&self, f: impl FnOnce(&mut (NdiItem, Shows)) -> T) -> T {
        f(&mut self.now.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn is_on_dante(&self, source: &str) -> bool {
        self.listed.as_ref().is_some_and(|l| l.is_on_dante(source))
    }

    pub fn feed(&self) -> &Arc<Feed> {
        &self.feed
    }

    /// The operator changed the item.
    pub fn set(&self, settings: NdiItem) {
        self.feed.set_gain(settings.gain_db);
        let vban = settings.vban.clone();
        let before = self
            .with(|now| std::mem::replace(&mut now.0, settings))
            .vban;
        if before != vban {
            *self.coming() = Coming::default();
        }
    }

    pub fn settings(&self) -> NdiItem {
        self.with(|now| now.0.clone())
    }

    pub fn shows(&self) -> Shows {
        self.with(|now| now.1)
    }

    fn coming(&self) -> MutexGuard<'_, Coming> {
        self.vban.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A packet came on `port`.
    pub fn packet(&self, port: u16, packet: &[u8], sender: Ipv4Addr, now: Instant) {
        let vban = self.settings().vban.filter(|vban| vban.port == port);
        let sound = vban.and_then(|vban| self.coming().take(&vban, packet, sender, now));
        if let Some((at_100ns, samples)) = sound {
            self.feed.heard(at_100ns, samples);
        }
    }

    /// Sound came over Dante (`dante_in`).
    pub fn dante(&self, at_100ns: i64, samples: Vec<f32>) {
        self.feed.heard(at_100ns, samples);
    }

    /// Its sound is a VBAN stream's or the Dante input's, and none comes.
    pub fn is_quiet(&self, now: Instant) -> bool {
        let settings = self.settings();
        if settings.dante {
            return !dante_in::global().receives();
        }
        settings.vban.is_some() && self.coming().is_quiet(now)
    }

    fn note(&self, shows: Shows) {
        let before = self.with(|now| std::mem::replace(&mut now.1, shows));
        self.log(before, shows);
    }

    #[cfg_attr(test, mutants::skip)] // a log line only
    fn log(&self, before: Shows, shows: Shows) {
        if before != shows {
            info!(item = self.item_id, source = %self.settings().source, ?shows, "ndi item");
        }
    }

    /// The thread that receives it; it ends with what is returned.
    #[cfg_attr(test, mutants::skip)] // needs the NDI runtime
    pub fn pictures(self: Arc<Self>, place: Place) -> Pictures {
        let follow = self.ndi.as_ref();
        let follow = follow.map(holders::input_follow);
        Pictures::by("paced-ndi-item", move |shared| {
            receive(shared, &self, place, follow);
        })
    }
}

/// The thread's body.
fn receive(shared: &Shared, live: &Arc<LiveNdi>, place: Place, follow: Option<InputFollow>) {
    let mut vban = VbanIn::new(live.clone());
    let mut dante = Listening::new(live.clone(), dante_in::global().clone());
    let mut receiving = Receiving::new(live, place, follow);
    let mut asked = Instant::now();
    loop {
        // Also while paused: the port is shared, so it is in nobody's way.
        vban.follow();
        dante.follow();
        match shared.asked_within(REST) {
            Ask::Asked => asked = Instant::now(),
            Ask::None => {
                receiving.rest(asked.elapsed());
                continue;
            }
            Ask::Gone => return,
        }
        let (picture, sound) = receiving.answer(asked);
        if let Some(held) = picture {
            shared.give(held);
        }
        if let Some((at_100ns, samples)) = sound {
            live.feed.heard(at_100ns, samples);
        }
    }
}

/// The sound of one ask: when it began and its samples.
type Heard = (i64, Vec<f32>);

struct Receiving<'a> {
    live: &'a LiveNdi,
    place: Place,
    follow: Option<InputFollow>,
    backend: Option<Arc<dyn NdiReceiveBackend>>,
    sync: Option<NdiFrameSync>,
    /// The source `sync` is of, or was tried for.
    source: String,
    retry_at: Option<Instant>,
    /// The picture converted last: its time, its place in memory, its part.
    last: Option<(i64, usize, Window)>,
    /// The black of an item that is sound alone was given.
    black: bool,
    /// When the sound began, and the frames of it that passed.
    sound: Option<(Instant, i64)>,
}

impl<'a> Receiving<'a> {
    fn new(live: &'a LiveNdi, place: Place, follow: Option<InputFollow>) -> Self {
        Self {
            live,
            place,
            follow,
            backend: None,
            sync: None,
            source: String::new(),
            retry_at: None,
            last: None,
            black: false,
            sound: None,
        }
    }

    /// One ask at `now`: a picture that is new, and the sound since the last.
    fn answer(&mut self, now: Instant) -> (Option<Held>, Option<Heard>) {
        let settings = self.live.settings();
        self.follow_span();
        if settings.source.is_empty() {
            (self.sync, self.last) = (None, None);
            self.live.note(Shows::Picture);
            let given = std::mem::replace(&mut self.black, true);
            return ((!given).then(black), None);
        }
        self.black = false;
        if self.live.is_on_dante(&settings.source) {
            (self.sync, self.last) = (None, None);
            self.live.note(Shows::Dante);
            return (None, None);
        }
        self.connect(&settings.source, now);
        let Some(sync) = self.sync.as_ref().filter(|sync| sync.connections() > 0) else {
            self.live.note(Shows::Waiting);
            self.last = None;
            return (None, None);
        };
        let video = sync.capture_video();
        let own = settings.vban.is_none() && !settings.dante;
        let sound = own.then(|| take_sound(sync, &mut self.sound, now));
        let picture = picture(&video, self.live, &settings, self.place, &mut self.last);
        (picture, sound.flatten())
    }

    /// Nothing was asked for `idle`.
    fn rest(&mut self, idle: Duration) {
        self.follow_span();
        if idle >= LET_GO {
            self.sync = None;
        }
    }

    fn follow_span(&mut self) {
        let Some(follow) = &mut self.follow else {
            return;
        };
        if follow.must_let_go() {
            info!(source = %self.source, "ndi item: the NDI runtime moved on - connecting again");
            (self.sync, self.backend) = (None, None);
        }
        if let Some(backend) = follow.poll() {
            (self.backend, self.retry_at) = (Some(backend), None);
        }
    }

    /// Have a receiver of `source`, when one can be made.
    fn connect(&mut self, source: &str, now: Instant) {
        if self.source != source {
            self.source = source.to_string();
            (self.sync, self.retry_at) = (None, None);
        }
        let waits = self.retry_at.is_some_and(|at| now < at);
        let (None, false, Some(backend)) = (&self.sync, waits, &self.backend) else {
            return;
        };
        self.last = None;
        match NdiFrameSync::connect(backend.clone(), source, RECV_NAME) {
            Ok(sync) => self.sync = Some(sync),
            Err(e) => {
                warn!(%e, source, "ndi item: no receiver - trying again");
                self.retry_at = Some(now + RETRY);
            }
        }
    }
}

/// The sound since the last call, at most [`SOUND_MOST`] of it.
fn take_sound(
    sync: &NdiFrameSync,
    since: &mut Option<(Instant, i64)>,
    now: Instant,
) -> Option<Heard> {
    let (start, passed) = since.get_or_insert((now, 0));
    let total = (now - *start).as_nanos() * VBAN_SAMPLE_RATE_HZ as u128 / 1_000_000_000;
    let total = total as i64;
    let frames = (total - *passed).min(SOUND_MOST);
    *passed = total;
    if frames == 0 {
        return None;
    }
    let sound = sync.capture_audio(
        VBAN_SAMPLE_RATE_HZ as i32,
        VBAN_CHANNELS as i32,
        frames as i32,
    );
    let at_100ns = (total - frames) * 10_000_000 / VBAN_SAMPLE_RATE_HZ;
    Some((at_100ns, sound.interleaved(VBAN_CHANNELS, frames as usize)))
}

/// The even part of a size the SDK gives.
fn even(size: i32) -> u32 {
    size.max(0) as u32 & !1
}

/// `video` as the program shows it; `None` when `last` is it, or it is none.
fn picture(
    video: &CapturedVideo<'_>,
    live: &LiveNdi,
    settings: &NdiItem,
    place: Place,
    last: &mut Option<(i64, usize, Window)>,
) -> Option<Held> {
    let plane = video.first_plane()?;
    let frame = video.frame();
    let whole = [FRAME_FORMAT_TYPE_PROGRESSIVE, FRAME_FORMAT_TYPE_INTERLEAVED];
    let window = settings.window(even(frame.xres), even(frame.yres));
    let this = (frame.timecode, frame.p_data as usize, window);
    if *last == Some(this) {
        return None;
    }
    *last = Some(this);
    let (width, height) = (window.width as usize, window.height as usize);
    let stride = frame.line_stride_in_bytes as usize;
    let from = window.y as usize * stride + window.x as usize * 2;
    let known = [FOURCC_UYVY, FOURCC_UYVA].contains(&frame.four_cc)
        && whole.contains(&frame.frame_format_type);
    let mut nv12 = frame_pool::take(sp_core::nv12::nv12_len(window.width, window.height));
    if !known || !uyvy_to_nv12(&plane[from..], width, height, stride, &mut nv12) {
        frame_pool::recycle(nv12);
        live.note(Shows::Unreadable);
        return None;
    }
    live.note(Shows::Picture);
    Some(Held {
        width: window.width,
        height: window.height,
        stride: window.width,
        video: Picture::Cpu(SharedFrame::placed(nv12, place)),
    })
}

#[cfg(test)]
#[path = "ndi_item_tests.rs"]
mod tests;
