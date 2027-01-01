//! #449: what arrives on the Dante device's two receive channels, as the
//! sound of an item (`ndi_item`): music a program on the PC plays into the
//! Windows output "Speakers (dsend)", or any other Dante sender patched there.
//!
//! The device's media thread writes each block into a ring ([`Writer`]: no
//! lock, no allocation; a full ring drops the block). While an item listens,
//! one thread hands what came to the [`Feed`] of each, stamped by its count of
//! frames: Dante's clock is not the program's, so the page producer's sound
//! stage follows it as it follows a VBAN sender's.
//!
//! [`Feed`]: crate::web_host::feed::Feed

use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use dlink::{Media, RxChannel, SubStatus};
use tracing::{info, warn};

use crate::playback::ndi_item::LiveNdi;
use crate::playback::vban_packet::{VBAN_CHANNELS, VBAN_SAMPLE_RATE_HZ};

/// The receive channels' names, as Dante Controller shows them.
pub const CHANNELS: [&str; 2] = ["Music L", "Music R"];
/// The ring: 200 ms of stereo.
const RING: usize = 19_200;
/// So often the thread takes what came.
const EVERY: Duration = Duration::from_millis(10);

/// The media thread's end of the ring.
pub struct Writer(rtrb::Producer<f32>);

impl Writer {
    /// One block. Whole frames only, so the channels never swap.
    pub fn take(&mut self, left: &[f64], right: &[f64]) {
        for (l, r) in left.iter().zip(right) {
            if self.0.slots() < VBAN_CHANNELS {
                return;
            }
            let _ = self.0.push(*l as f32);
            let _ = self.0.push(*r as f32);
        }
    }
}

#[derive(Default)]
struct State {
    items: Vec<Arc<LiveNdi>>,
    ring: Option<rtrb::Consumer<f32>>,
    /// The running device's.
    media: Option<Arc<Media>>,
    reads: bool,
}

/// The Dante input of this process.
#[derive(Default)]
pub struct DanteIn(Mutex<State>);

/// The one the output's device writes into.
pub fn global() -> &'static Arc<DanteIn> {
    static IN: LazyLock<Arc<DanteIn>> = LazyLock::new(Arc::default);
    &IN
}

impl DanteIn {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The ring of a device that starts, in place of the one before.
    pub fn writer(&self) -> Writer {
        let (writer, reader) = rtrb::RingBuffer::new(RING);
        self.lock().ring = Some(reader);
        Writer(writer)
    }

    /// The device that runs now, `None` once it is closed.
    pub fn device(&self, media: Option<Arc<Media>>) {
        self.lock().media = media;
    }

    /// Whether somebody's sound arrives, silence included.
    pub fn receives(&self) -> bool {
        let media = self.lock().media.clone();
        media.is_some_and(|media| any_receives(&media.rx_channels()))
    }

    /// `live` takes the sound, until [`Self::leave`].
    fn join(self: &Arc<Self>, live: &Arc<LiveNdi>) {
        let mut state = self.lock();
        state.items.push(live.clone());
        if std::mem::replace(&mut state.reads, true) {
            return;
        }
        // What lies in the ring is old.
        state.take();
        let input = self.clone();
        let thread = std::thread::Builder::new().name("dante-in".to_string());
        if let Err(e) = thread.spawn(move || input.read()) {
            state.reads = false;
            warn!(%e, "dante in: no thread - the item stays silent");
        }
    }

    fn leave(&self, live: &Arc<LiveNdi>) {
        self.lock().items.retain(|item| !Arc::ptr_eq(item, live));
    }

    /// The thread: it ends with the last item.
    fn read(&self) {
        info!("dante in: an item listens");
        let mut frames = 0;
        loop {
            let (items, sound) = {
                let mut state = self.lock();
                if state.items.is_empty() {
                    state.reads = false;
                    return;
                }
                (state.items.clone(), state.take())
            };
            if !sound.is_empty() {
                let at_100ns = frames * 10_000_000 / VBAN_SAMPLE_RATE_HZ;
                frames += (sound.len() / VBAN_CHANNELS) as i64;
                for live in items {
                    live.dante(at_100ns, sound.clone());
                }
            }
            std::thread::sleep(EVERY);
        }
    }
}

impl State {
    /// The whole frames that came.
    fn take(&mut self) -> Vec<f32> {
        let Some(ring) = &mut self.ring else {
            return Vec::new();
        };
        let whole = ring.slots() / VBAN_CHANNELS * VBAN_CHANNELS;
        let mut sound = vec![0.0; whole];
        let _ = ring.pop_partial_slice(&mut sound);
        sound
    }
}

fn any_receives(channels: &[RxChannel]) -> bool {
    let receiving = Some(SubStatus::Receiving);
    channels.iter().any(|channel| channel.status == receiving)
}

/// One live item's place at the Dante input; free when this is dropped.
pub struct Listening {
    live: Arc<LiveNdi>,
    input: Arc<DanteIn>,
    listens: bool,
}

impl Listening {
    pub fn new(live: Arc<LiveNdi>, input: Arc<DanteIn>) -> Self {
        Self {
            live,
            input,
            listens: false,
        }
    }

    /// Listen when the item's settings say so now.
    pub fn follow(&mut self) {
        self.set(self.live.settings().dante);
    }

    fn set(&mut self, listens: bool) {
        match (self.listens, listens) {
            (false, true) => self.input.join(&self.live),
            (true, false) => self.input.leave(&self.live),
            _ => {}
        }
        self.listens = listens;
    }
}

impl Drop for Listening {
    fn drop(&mut self) {
        self.set(false);
    }
}

#[cfg(test)]
#[path = "dante_in_tests.rs"]
mod tests;
