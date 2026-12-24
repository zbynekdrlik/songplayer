use std::sync::mpsc;
use std::time::Instant;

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

#[test]
fn a_rest_lasts_unless_the_producer_goes() {
    let shared = Shared::default();
    let (start, time) = (Instant::now(), Duration::from_millis(60));
    assert!(shared.rest(time));
    assert!(start.elapsed() >= time, "{:?}", start.elapsed());
    shared.lock().stop = true;
    let start = Instant::now();
    assert!(!shared.rest(WAIT));
    assert!(start.elapsed() < WAIT);
}

#[test]
fn a_wait_for_an_ask_ends_with_it_or_with_its_time() {
    let shared = Shared::default();
    let start = Instant::now();
    let short = Duration::from_millis(50);
    assert_eq!(shared.asked_within(short), Ask::None);
    assert!(start.elapsed() >= short);
    let long = Duration::from_secs(60);
    shared.lock().asked = true;
    assert_eq!(shared.asked_within(long), Ask::Asked);
    assert_eq!(shared.asked_within(short), Ask::None, "one ask, once");
    shared.lock().stop = true;
    assert_eq!(shared.asked_within(long), Ask::Gone);
    assert!(start.elapsed() < long);
}

fn number(held: Option<Held>) -> Option<u8> {
    held.map(|held| match &held.video {
        Picture::Cpu(nv12) => nv12[0],
        Picture::Gpu(_) => panic!("a page's picture is in memory"),
    })
}

/// Ask as the producer does, until the reader is at a picture. Which one.
fn read(pictures: &mut Pictures, asked: &mpsc::Receiver<i64>) -> i64 {
    let end = Instant::now() + WAIT;
    while Instant::now() < end {
        pictures.newest();
        if let Ok(number) = asked.recv_timeout(Duration::from_millis(10)) {
            return number;
        }
    }
    panic!("nothing was read");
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
    assert_eq!(read(&mut pictures, &asked), 1);
    // The card is stuck: every question is answered with what there is.
    for _ in 0..50 {
        assert_eq!(number(pictures.newest()), None);
    }
    show(&feed, 2);
    show(&feed, 3);
    go.send(true).unwrap();
    let held = until(&mut pictures, 1);
    assert_eq!((held.width, held.height, held.stride), (6, 2, 6));
    assert_eq!(read(&mut pictures, &asked), 3, "never an old one");
    show(&feed, 4);
    assert_eq!(number(pictures.newest()), Some(1));
    go.send(true).unwrap();
    until(&mut pictures, 3);
    // Gone in the middle of a read: the thread ends after it.
    assert_eq!(read(&mut pictures, &asked), 4);
    drop(pictures);
    drop(go);
    assert_eq!(
        asked.recv_timeout(WAIT),
        Err(mpsc::RecvTimeoutError::Disconnected)
    );
}

#[test]
fn a_read_waits_for_the_ask() {
    let feed = feed(10);
    let (mut pictures, asked, go) = pictures(&feed);
    show(&feed, 1);
    let unasked = asked.recv_timeout(Duration::from_millis(100));
    assert_eq!(unasked, Err(mpsc::RecvTimeoutError::Timeout));
    show(&feed, 2);
    go.send(true).unwrap();
    until(&mut pictures, 2);
    assert_eq!(asked.recv_timeout(WAIT), Ok(2), "what is newest then");
}

#[test]
fn one_ask_is_one_picture_tried_until_the_next_ask_is_due() {
    let feed = feed(26);
    let (asked_tx, asked) = mpsc::channel();
    let (go, go_rx) = mpsc::channel();
    let mut reading = Reading {
        reader: Slow(asked_tx, go_rx),
        place: Place::Fit,
        last: None,
    };
    let shared = Shared::default();
    let mut answer = |goes: &[bool]| {
        for got in goes {
            go.send(*got).unwrap();
        }
        assert!(reading.answer(&shared, &feed));
        let tried = asked.try_iter().collect::<Vec<_>>();
        (tried, number(shared.lock().newest.clone()))
    };
    assert_eq!(answer(&[]), (vec![], None), "no picture yet");
    show(&feed, 1);
    assert_eq!(answer(&[false, false, true]), (vec![1; 3], Some(1)));
    assert_eq!(answer(&[]), (vec![], Some(1)), "a still page");
    show(&feed, 2);
    assert_eq!(answer(&[false; TRIES]), (vec![2; TRIES], Some(1)));
    assert_eq!(answer(&[true]), (vec![2], Some(2)), "at the next ask");
    shared.lock().stop = true;
    show(&feed, 3);
    go.send(false).unwrap();
    assert!(!reading.answer(&shared, &feed), "the producer went");
}

/// The program's slots over a page of 60 pictures a second, whose clock is not
/// the program's, with asks that are not quite in time.
#[test]
fn a_page_of_60_a_second_goes_in_steps_of_two() {
    struct Now;
    impl ReadPage for Now {
        fn read(&mut self, shown: &Shown, picture: &mut Nv12) -> bool {
            picture.width = shown.at_100ns as u32;
            true
        }
    }
    let feed = feed(22);
    let mut reading = Reading {
        reader: Now,
        place: Place::Fit,
        last: None,
    };
    let (mut painted, mut steps, mut before) = (0, [0; 5], 0);
    for slot in 1..=3_000u64 {
        // Up to 3 ms late.
        let ask_us = slot * 33_333 + (slot * 7 % 4) * 1_000;
        while (painted + 1) * 16_680 <= ask_us {
            painted += 1;
            show(&feed, painted as i64);
        }
        let Read::New(held) = reading.newest(&feed) else {
            panic!("slot {slot} has no new picture");
        };
        steps[(held.width - before) as usize] += 1;
        before = held.width;
        assert!(matches!(reading.newest(&feed), Read::Nothing));
    }
    // Only while the page's clock passes the asks'.
    assert!(steps[2] >= 2_600, "{steps:?}");
}

#[test]
fn a_picture_that_cannot_be_read_gives_its_buffer_back_and_is_tried_again() {
    let feed = feed(14);
    let len = 14 * 2 * 3 / 2;
    let (mut pictures, asked, go) = pictures(&feed);
    show(&feed, 1);
    for _ in 0..3 {
        assert_eq!(read(&mut pictures, &asked), 1);
        go.send(false).unwrap();
    }
    assert_eq!(read(&mut pictures, &asked), 1);
    drop(pictures);
    go.send(false).unwrap();
    let ended = asked.recv_timeout(WAIT);
    assert_eq!(ended, Err(mpsc::RecvTimeoutError::Disconnected));
    assert_eq!(frame_pool::pool_len(len), 1, "one buffer for the four");
}
