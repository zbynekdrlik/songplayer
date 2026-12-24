//! What a loaded page gives: its newest picture and its sound (#415). The
//! client puts them in; the presentation's pipeline takes them out
//! (`playback::page_producer`), the operator's view the pictures too. A
//! reader that does not come costs nothing: only the newest picture and the
//! last second of sound are kept.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use sp_web::protocol::{Picture, Pixels, Sound};

/// Samples kept: one second of 48 kHz stereo.
const MAX_SAMPLES: usize = 96_000;
/// The loudest sample taken: 12 dB over full scale.
const LOUDEST: f32 = 4.0;

/// A texture of the host, opened for SongPlayer (an NT handle on Windows).
#[cfg(windows)]
pub type SharedTexture = std::os::windows::io::OwnedHandle;
#[cfg(not(windows))]
pub type SharedTexture = u64;

/// The page's shared textures, see [`sp_web::protocol::Textures`].
#[derive(Debug)]
pub struct TextureSet {
    pub set: u64,
    pub width: u32,
    pub height: u32,
    pub pixels: Pixels,
    pub adapter: i64,
    pub textures: Vec<SharedTexture>,
}

/// Where the newest picture is.
#[derive(Debug, Clone)]
pub struct Shown {
    pub textures: Arc<TextureSet>,
    /// Below `textures.textures.len()`.
    pub slot: usize,
    pub at_100ns: i64,
}

#[derive(Default)]
struct Inner {
    textures: Option<Arc<TextureSet>>,
    shown: Option<Shown>,
    sound: VecDeque<(i64, Vec<f32>)>,
    kept: usize,
    counts: Counts,
    /// The program may show it.
    open: bool,
    /// `shown` is not of the document before the present one.
    fresh: bool,
    gain_db: f64,
}

/// Since the page was loaded.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct Counts {
    pub pictures: u64,
    pub sound_blocks: u64,
}

#[derive(Default)]
pub struct Feed(Mutex<Inner>);

impl Feed {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The host made new textures. The last picture of the old ones stays
    /// until the first of the new ones.
    pub fn textures(&self, set: TextureSet) {
        self.lock().textures = Some(Arc::new(set));
    }

    /// A new picture; `false` when it names a texture that is not there.
    pub fn picture(&self, picture: Picture) -> bool {
        let mut inner = self.lock();
        let Some(textures) = inner.textures.clone().filter(|t| t.set == picture.set) else {
            return false;
        };
        if picture.slot >= textures.textures.len() {
            return false;
        }
        inner.counts.pictures += 1;
        inner.shown = Some(Shown {
            textures,
            slot: picture.slot,
            at_100ns: picture.at_100ns,
        });
        inner.fresh = true;
        true
    }

    /// A block of sound; beyond a second the oldest goes.
    pub fn sound(&self, sound: Sound) {
        self.heard(sound.at_100ns, sound.samples);
    }

    /// A block of sound that began at `at_100ns`. A page and a computer on the
    /// network may send anything, and the EQ after it would keep a NaN.
    pub fn heard(&self, at_100ns: i64, mut samples: Vec<f32>) {
        for s in &mut samples {
            *s = if s.is_finite() {
                s.clamp(-LOUDEST, LOUDEST)
            } else {
                0.0
            };
        }
        let mut inner = self.lock();
        inner.counts.sound_blocks += 1;
        inner.kept += samples.len();
        inner.sound.push_back((at_100ns, samples));
        while inner.kept > MAX_SAMPLES
            && let Some((_, old)) = inner.sound.pop_front()
        {
            inner.kept -= old.len();
        }
    }

    /// The page is there: the program may show it.
    pub fn open(&self) {
        self.lock().open = true;
    }

    /// The page is loaded anew or is not there: the program keeps the picture
    /// it has.
    pub fn hold(&self) {
        self.lock().open = false;
    }

    /// A new document took the page's place. Held, the program must not get
    /// what was painted before it: Chromium's error page, or the old address.
    /// Open, a link is followed in sight.
    pub fn committed(&self) {
        let mut inner = self.lock();
        inner.fresh &= inner.open;
    }

    pub fn is_open(&self) -> bool {
        self.lock().open
    }

    /// The page's volume.
    pub fn set_gain(&self, gain_db: f64) {
        self.lock().gain_db = gain_db;
    }

    pub fn gain_db(&self) -> f64 {
        self.lock().gain_db
    }

    /// The newest picture of the document that is there, for the program.
    pub fn for_program(&self) -> Option<Shown> {
        let inner = self.lock();
        inner.shown.clone().filter(|_| inner.open && inner.fresh)
    }

    /// The newest picture.
    pub fn shown(&self) -> Option<Shown> {
        self.lock().shown.clone()
    }

    /// The sound since the last call: when each block began and its samples.
    pub fn take_sound(&self) -> VecDeque<(i64, Vec<f32>)> {
        let mut inner = self.lock();
        inner.kept = 0;
        std::mem::take(&mut inner.sound)
    }

    pub fn counts(&self) -> Counts {
        self.lock().counts
    }

    /// The host is gone, and its textures' content with it.
    pub fn end(&self) {
        let mut inner = self.lock();
        *inner = Inner {
            counts: inner.counts,
            gain_db: inner.gain_db,
            ..Inner::default()
        };
    }
}

#[cfg(test)]
#[cfg(not(windows))]
mod tests {
    use super::*;
    use sp_web::protocol::Page;

    fn set(set: u64) -> TextureSet {
        TextureSet {
            set,
            width: 4,
            height: 2,
            pixels: Pixels::Bgra8,
            adapter: 1,
            textures: vec![11, 12],
        }
    }

    fn picture(set: u64, slot: usize) -> Picture {
        Picture {
            set,
            slot,
            at_100ns: 5,
        }
    }

    fn block(at_100ns: i64, samples: usize) -> Sound {
        Sound {
            page: Page { id: 1, run: 1 },
            at_100ns,
            samples: vec![0.0; samples],
        }
    }

    #[test]
    fn a_picture_needs_its_texture() {
        let feed = Feed::default();
        assert!(!feed.picture(picture(1, 0)), "no textures yet");
        feed.textures(set(1));
        assert!(feed.shown().is_none(), "no picture yet");
        assert!(!feed.picture(picture(1, 2)), "no such slot");
        assert!(feed.picture(picture(1, 1)));
        feed.textures(set(2));
        assert_eq!(feed.shown().unwrap().textures.set, 1, "the old one stands");
        assert!(
            !feed.picture(picture(1, 0)),
            "the old textures are replaced"
        );
        assert!(feed.picture(picture(2, 0)));
        let shown = feed.shown().unwrap();
        assert_eq!((shown.textures.set, shown.slot), (2, 0));
        assert!(feed.for_program().is_none(), "not there yet");
        feed.open();
        assert_eq!(feed.for_program().unwrap().slot, 0);
        feed.set_gain(-3.0);
        assert_eq!(feed.counts().pictures, 2);
        feed.end();
        assert!(feed.shown().is_none() && !feed.picture(picture(2, 0)));
        assert_eq!(feed.counts().pictures, 2);
        assert_eq!((feed.is_open(), feed.gain_db()), (false, -3.0));
    }

    #[test]
    fn the_program_gets_nothing_from_before_the_document() {
        let feed = Feed::default();
        feed.textures(set(1));
        feed.picture(picture(1, 0));
        feed.committed();
        feed.open();
        assert!(feed.for_program().is_none(), "the error page before it");
        assert!(feed.shown().is_some(), "the operator still sees it");
        feed.picture(picture(1, 1));
        assert_eq!(feed.for_program().unwrap().slot, 1);
        // A link followed on the wall: the old one stands till the new paints.
        feed.committed();
        assert_eq!(feed.for_program().unwrap().slot, 1);
    }

    /// The network or a page may send anything; the EQ after it would keep it.
    #[test]
    fn sound_that_is_none_is_silent_and_the_loudest_is_limited() {
        let feed = Feed::default();
        let wild = [f32::NAN, f32::INFINITY, 1e38, -9.0, 4.0, -0.5];
        feed.heard(7, wild.to_vec());
        let sound = feed.take_sound().pop_front().unwrap();
        assert_eq!(sound, (7, vec![0.0, 0.0, 4.0, -4.0, 4.0, -0.5]));
    }

    #[test]
    fn only_the_last_second_of_sound_is_kept() {
        let feed = Feed::default();
        for i in 0..6 {
            feed.sound(block(i, MAX_SAMPLES / 4));
        }
        let kept: Vec<i64> = feed.take_sound().iter().map(|b| b.0).collect();
        assert_eq!(kept, [2, 3, 4, 5]);
        assert!(feed.take_sound().is_empty());
        for i in 0..4 {
            feed.sound(block(i, MAX_SAMPLES / 4));
        }
        assert_eq!(feed.take_sound().len(), 4, "counted from zero again");
        assert_eq!(feed.counts().sound_blocks, 10);
        feed.sound(block(9, 2));
        feed.end();
        assert!(feed.take_sound().is_empty());
    }
}
