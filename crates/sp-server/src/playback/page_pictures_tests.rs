use std::sync::mpsc;

use super::*;
use crate::web_host::feed::TextureSet;
use sp_web::protocol::{Picture as Told, Pixels};

const WAIT: Duration = Duration::from_secs(10);

/// Of a size no other test takes from the pool.
fn feed(width: u32) -> Arc<Feed> {
    let feed = Arc::new(Feed::default());
    feed.textures(TextureSet {
        set: 1,
        width,
        height: 2,
        pixels: Pixels::Bgra8,
        adapter: 1,
        textures: vec![0, 1],
    });
    feed.open();
    feed
}

fn show(feed: &Feed, number: i64) {
    assert!(feed.picture(Told {
        set: 1,
        slot: 0,
        at_100ns: number,
    }));
}

/// Says each picture it is asked for and reads it when it is let. A picture is
/// its number in every byte.
struct Slow(mpsc::Sender<i64>, mpsc::Receiver<bool>);

impl ReadPage for Slow {
    fn read(&mut self, shown: &Shown, picture: &mut Nv12) -> bool {
        self.0.send(shown.at_100ns).unwrap();
        let got = self.1.recv().unwrap_or(false);
        (picture.width, picture.height) = (shown.textures.width, shown.textures.height);
        let len = Nv12::bytes_of(&shown.textures);
        picture.bytes.resize(len, shown.at_100ns as u8);
        got
    }
}

fn pictures(feed: &Arc<Feed>) -> (Pictures, mpsc::Receiver<i64>, mpsc::Sender<bool>) {
    let (asked_tx, asked) = mpsc::channel();
    let (go, go_rx) = mpsc::channel();
    let reader = move || Slow(asked_tx, go_rx);
    (Pictures::of(feed.clone(), Place::Fit, reader), asked, go)
}

fn number(held: Option<Held>) -> Option<u8> {
    held.map(|held| match &held.video {
        Picture::Cpu(nv12) => nv12[0],
        Picture::Gpu(_) => panic!("a page's picture is in memory"),
    })
}

/// Ask as the producer does, until `want` is the newest.
fn until(pictures: &mut Pictures, want: u8) -> Held {
    let end = Instant::now() + WAIT;
    loop {
        let held = pictures.newest();
        if number(held.clone()) == Some(want) {
            return held.unwrap();
        }
        assert!(Instant::now() < end, "{want} did not come");
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn a_read_that_hangs_holds_nobody_and_the_newest_comes_after_it() {
    let feed = feed(6);
    let (mut pictures, asked, go) = pictures(&feed);
    show(&feed, 1);
    assert_eq!(number(pictures.newest()), None);
    assert_eq!(asked.recv_timeout(WAIT), Ok(1));
    // The card is stuck: every question is answered with what there is.
    for _ in 0..50 {
        assert_eq!(number(pictures.newest()), None);
    }
    show(&feed, 2);
    show(&feed, 3);
    go.send(true).unwrap();
    let held = until(&mut pictures, 1);
    assert_eq!((held.width, held.height, held.stride), (6, 2, 6));
    until(&mut pictures, 1);
    assert_eq!(asked.recv_timeout(WAIT), Ok(3), "never an old one");
    show(&feed, 4);
    assert_eq!(number(pictures.newest()), Some(1));
    go.send(true).unwrap();
    until(&mut pictures, 3);
    // Gone in the middle of a read: the thread ends after it.
    assert_eq!(asked.recv_timeout(WAIT), Ok(4));
    drop(pictures);
    drop(go);
    assert_eq!(
        asked.recv_timeout(WAIT),
        Err(mpsc::RecvTimeoutError::Disconnected)
    );
}

#[test]
fn a_still_page_is_read_once_and_a_paused_one_not_at_all() {
    let feed = feed(10);
    let (mut pictures, asked, go) = pictures(&feed);
    show(&feed, 1);
    // Nobody asked for it yet.
    assert!(asked.recv_timeout(Duration::from_millis(50)).is_err());
    for _ in 0..3 {
        go.send(true).unwrap();
    }
    until(&mut pictures, 1);
    for _ in 0..20 {
        until(&mut pictures, 1);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(asked.try_iter().collect::<Vec<_>>(), [1]);
    std::thread::sleep(2 * UNASKED);
    show(&feed, 2);
    std::thread::sleep(2 * POLL);
    assert_eq!(asked.try_iter().count(), 0, "paused");
    until(&mut pictures, 2);
}

#[test]
fn a_picture_that_cannot_be_read_gives_its_buffer_back_and_is_tried_again() {
    let feed = feed(14);
    let len = 14 * 2 * 3 / 2;
    let (mut pictures, asked, go) = pictures(&feed);
    show(&feed, 1);
    pictures.newest();
    for _ in 0..2 {
        go.send(false).unwrap();
    }
    for _ in 0..3 {
        pictures.newest();
        assert_eq!(asked.recv_timeout(WAIT), Ok(1));
    }
    // The third read holds the one buffer there is.
    assert_eq!(frame_pool::pool_len(len), 0);
    go.send(false).unwrap();
    pictures.newest();
    assert_eq!(asked.recv_timeout(WAIT), Ok(1));
    go.send(true).unwrap();
    until(&mut pictures, 1);
    assert_eq!(frame_pool::pool_len(len), 0, "the program has it now");
}

/// A page's program shows 30 pictures of its 60.
#[test]
fn it_does_not_read_every_picture_of_a_fast_page() {
    struct Count(mpsc::Sender<Instant>);
    impl ReadPage for Count {
        fn read(&mut self, _: &Shown, picture: &mut Nv12) -> bool {
            picture.bytes.resize(8, 0);
            self.0.send(Instant::now()).is_ok()
        }
    }
    let feed = feed(18);
    let (tx, rx) = mpsc::channel();
    let mut pictures = Pictures::of(feed.clone(), Place::Fit, || Count(tx));
    let mut reads = Vec::new();
    for n in 0.. {
        show(&feed, n);
        pictures.newest();
        reads.extend(rx.try_iter());
        if reads.len() == 6 {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    let near = reads.windows(2).map(|w| w[1] - w[0]).min().unwrap();
    // The clock of the read is taken a little after the one of its turn.
    assert!(near >= READ_EVERY - Duration::from_millis(10), "{near:?}");
}
