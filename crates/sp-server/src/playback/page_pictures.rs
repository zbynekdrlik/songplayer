//! #415: a playing page's pictures, read off the graphics card by a thread of
//! their own. A read waits for the page host's lock and for the card (stalls
//! of 40 to 190 ms were measured), and the page's sound must not wait with it:
//! the producer takes the newest finished picture and never waits.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use sp_core::fit::Place;
use sp_decoder::frame_pool;
use tracing::warn;

use crate::playback::decode_thread::spawn_decode_thread;
use crate::playback::frame_buf::SharedFrame;
use crate::playback::paced_producer::Held;
use crate::playback::picture::Picture;
use crate::web_host::feed::{Feed, Shown};
use crate::web_host::picture::{Nv12, ReadPage};

/// From one read to the next: a page is painted 60 times a second, the
/// program shows 30.
const READ_EVERY: Duration = Duration::from_millis(25);
/// How often is looked for a new picture.
const POLL: Duration = Duration::from_millis(4);
/// Nobody asked for this long (the item is paused): nothing is read.
const UNASKED: Duration = Duration::from_millis(250);

/// Where the producer gets its pictures.
pub trait Look {
    /// The newest picture that is ready, the same one until the next is.
    /// Never waits.
    fn newest(&mut self) -> Option<Held>;
}

#[derive(Default)]
struct State {
    newest: Option<Held>,
    asked: Option<Instant>,
    stop: bool,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    bell: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Wait `time`, or less when the producer went. `false`: it did.
    fn rest(&self, time: Duration) -> bool {
        let state = self.lock();
        let wait = self.bell.wait_timeout_while(state, time, |s| !s.stop);
        !wait.unwrap_or_else(PoisonError::into_inner).0.stop
    }

    /// Wait until somebody wants pictures. `false`: the producer went.
    fn wanted(&self) -> bool {
        let idle = |s: &mut State| !s.stop && s.asked.is_none_or(|at| at.elapsed() > UNASKED);
        let wait = self.bell.wait_while(self.lock(), idle);
        !wait.unwrap_or_else(PoisonError::into_inner).stop
    }
}

/// The thread's end that the producer holds. Dropped, the thread ends by
/// itself; nobody waits for the read it is in.
pub struct Pictures(Arc<Shared>);

impl Pictures {
    /// `reader` is made on the thread, which owns its graphics device.
    pub fn of<R: ReadPage>(
        feed: Arc<Feed>,
        place: Place,
        reader: impl FnOnce() -> R + Send + 'static,
    ) -> Self {
        let shared = Arc::<Shared>::default();
        let ours = shared.clone();
        let started = spawn_decode_thread("paced-page-pictures".into(), move || {
            read(&ours, &feed, place, reader());
        });
        if let Err(e) = started {
            warn!(%e, "web page: the thread that reads its pictures did not start");
        }
        Self(shared)
    }
}

impl Look for Pictures {
    fn newest(&mut self) -> Option<Held> {
        let mut state = self.0.lock();
        state.asked = Some(Instant::now());
        self.0.bell.notify_one();
        state.newest.clone()
    }
}

impl Drop for Pictures {
    fn drop(&mut self) {
        self.0.lock().stop = true;
        self.0.bell.notify_one();
    }
}

fn same(a: &Shown, b: &Shown) -> bool {
    Arc::ptr_eq(&a.textures, &b.textures) && (a.slot, a.at_100ns) == (b.slot, b.at_100ns)
}

/// How long to rest: `took` is the time a read took, `None` when there was
/// nothing to read.
fn until_next(took: Option<Duration>) -> Duration {
    took.map_or(POLL, |took| READ_EVERY.saturating_sub(took))
}

/// The thread's body.
fn read(shared: &Shared, feed: &Feed, place: Place, mut reader: impl ReadPage) {
    let mut last: Option<Shown> = None;
    while shared.wanted() {
        let start = Instant::now();
        let new = feed.for_program();
        let new = new.filter(|shown| !last.as_ref().is_some_and(|last| same(last, shown)));
        let read = new.and_then(|shown| {
            let mut picture = Nv12 {
                bytes: frame_pool::take(Nv12::bytes_of(&shown.textures)),
                ..Nv12::default()
            };
            if !reader.read(&shown, &mut picture) {
                frame_pool::recycle(picture.bytes);
                return None;
            }
            Some((shown, picture))
        });
        let took = read.is_some().then(|| start.elapsed());
        if let Some((shown, picture)) = read {
            last = Some(shown);
            let held = Held {
                width: picture.width,
                height: picture.height,
                stride: picture.width,
                video: Picture::Cpu(SharedFrame::placed(picture.bytes, place)),
            };
            // The one before is dropped after the lock.
            let _before = shared.lock().newest.replace(held);
        }
        if !shared.rest(until_next(took)) {
            return;
        }
    }
}

#[cfg(all(test, not(windows)))]
#[path = "page_pictures_tests.rs"]
mod tests;
