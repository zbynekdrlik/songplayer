//! #415: a playing page's pictures (or an NDI input's, `ndi_item`), read off the
//! graphics card by a thread of their own. A read waits for the page host's lock and for the card (stalls
//! of 40 to 190 ms were measured), and the page's sound must not wait with it:
//! the producer takes the newest finished picture and never waits.
//!
//! The producer's ask is what starts a read, of the picture that is newest
//! then; its next ask gets it, one slot later. So the pictures are taken in the
//! program's own rhythm: a clock of the reader's own would beat with the
//! page's 60 and the program's 30, and steps of one and three pictures would
//! mix with those of two.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use sp_core::fit::Place;
use sp_decoder::frame_pool;
use tracing::warn;

use crate::playback::decode_thread::spawn_decode_thread;
use crate::playback::frame_buf::SharedFrame;
use crate::playback::paced_producer::Held;
use crate::playback::picture::Picture;
use crate::web_host::feed::{Feed, Shown};
use crate::web_host::picture::{Nv12, ReadPage};

/// A picture that could not be read is tried again after this, so often: until
/// about the next slot, which asks again.
const TRY_AGAIN: Duration = Duration::from_millis(4);
const TRIES: usize = 6;

/// Where the producer gets its pictures.
pub trait Look {
    /// The picture that was newest at the last call (an older one when it is
    /// not read yet), and read the one that is newest now. Never waits.
    fn newest(&mut self) -> Option<Held>;
}

#[derive(Default)]
struct State {
    newest: Option<Held>,
    /// Since the thread looked last.
    asked: bool,
    stop: bool,
}

/// What came of a wait for the producer.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Ask {
    Asked,
    /// Nothing in that time: the item is paused.
    None,
    /// The producer went.
    Gone,
}

#[derive(Default)]
pub(super) struct Shared {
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

    /// Wait until a picture is asked for. `false`: the producer went.
    pub(super) fn asked(&self) -> bool {
        let wait = self.bell.wait_while(self.lock(), |s| !s.stop && !s.asked);
        let mut state = wait.unwrap_or_else(PoisonError::into_inner);
        state.asked = false;
        !state.stop
    }

    /// Wait until a picture is asked for, at most `time`.
    pub(super) fn asked_within(&self, time: Duration) -> Ask {
        let idle = |s: &mut State| !s.stop && !s.asked;
        let wait = self.bell.wait_timeout_while(self.lock(), time, idle);
        let mut state = wait.unwrap_or_else(PoisonError::into_inner).0;
        match (state.stop, std::mem::take(&mut state.asked)) {
            (true, _) => Ask::Gone,
            (false, true) => Ask::Asked,
            (false, false) => Ask::None,
        }
    }

    /// The producer's next ask gets `held`.
    pub(super) fn give(&self, held: Held) {
        // The one before is dropped after the lock.
        let _before = self.lock().newest.replace(held);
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
        Self::by("paced-page-pictures", move |shared| {
            read(shared, &feed, place, reader());
        })
    }

    /// The page's, read off the graphics card.
    #[cfg(windows)]
    #[cfg_attr(test, mutants::skip)] // Windows only
    pub(crate) fn of_page(feed: &Arc<Feed>, place: Place) -> Self {
        Self::of(
            feed.clone(),
            place,
            crate::web_host::picture::Reader::default,
        )
    }

    /// The pictures `body` gives, on a thread named `thread`.
    pub(super) fn by(thread: &str, body: impl FnOnce(&Shared) + Send + 'static) -> Self {
        let shared = Arc::<Shared>::default();
        let ours = shared.clone();
        if let Err(e) = spawn_decode_thread(thread.into(), move || body(&ours)) {
            warn!(%e, thread, "the thread that gives an item's pictures did not start");
        }
        Self(shared)
    }
}

impl Look for Pictures {
    fn newest(&mut self) -> Option<Held> {
        let mut state = self.0.lock();
        state.asked = true;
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

/// What came of one try.
enum Read {
    /// The newest one is read already.
    Nothing,
    New(Held),
    Failed,
}

/// Reads each picture of the feed at most once.
struct Reading<R> {
    reader: R,
    place: Place,
    last: Option<Shown>,
}

impl<R: ReadPage> Reading<R> {
    fn newest(&mut self, feed: &Feed) -> Read {
        let new = feed.for_program();
        let known = |shown: &Shown| self.last.as_ref().is_some_and(|last| same(last, shown));
        let Some(shown) = new.filter(|shown| !known(shown)) else {
            return Read::Nothing;
        };
        let mut picture = Nv12 {
            bytes: frame_pool::take(Nv12::bytes_of(&shown.textures)),
            ..Nv12::default()
        };
        if !self.reader.read(&shown, &mut picture) {
            frame_pool::recycle(picture.bytes);
            return Read::Failed;
        }
        self.last = Some(shown);
        Read::New(Held {
            width: picture.width,
            height: picture.height,
            stride: picture.width,
            video: Picture::Cpu(SharedFrame::placed(picture.bytes, self.place)),
        })
    }

    /// One ask. `false`: the producer went.
    fn answer(&mut self, shared: &Shared, feed: &Feed) -> bool {
        for _ in 0..TRIES {
            match self.newest(feed) {
                Read::Nothing => break,
                Read::New(held) => {
                    shared.give(held);
                    break;
                }
                Read::Failed => {
                    if !shared.rest(TRY_AGAIN) {
                        return false;
                    }
                }
            }
        }
        true
    }
}

/// The thread's body.
fn read(shared: &Shared, feed: &Feed, place: Place, reader: impl ReadPage) {
    let mut reading = Reading {
        reader,
        place,
        last: None,
    };
    while shared.asked() && reading.answer(shared, feed) {}
}

#[cfg(test)]
#[cfg(not(windows))]
#[path = "page_pictures_tests.rs"]
mod tests;
