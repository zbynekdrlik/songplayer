use super::*;
use crate::playback::frame_buf::SharedFrame;
use crate::playback::pacer::{PacedSink, Pacer};
use crate::playback::playlist_fx::FxRegister;
use crate::playback::preview::PreviewTap;
use crate::playback::preview::preview_stream::StreamTap;
use crate::playback::wallclock::WallClock;
use crate::web_host::feed::TextureSet;
use sp_core::fit::Place;
use sp_core::presentation_trim::Trim;
use sp_ndi::AudioFrame;
use sp_web::protocol::{Page, Picture as Told, Pixels, Sound};

/// A page's picture is its number in every byte. It is read between two asks.
struct Fake {
    feed: Arc<Feed>,
    newest: Option<Held>,
}

impl Look for Fake {
    fn newest(&mut self) -> Option<Held> {
        let before = self.newest.clone();
        if let Some(shown) = self.feed.for_program() {
            let nv12 = SharedFrame::placed(vec![shown.at_100ns as u8; 12], Place::Fit);
            self.newest = Some(Held {
                width: 4,
                height: 2,
                stride: 4,
                video: Picture::Cpu(nv12),
            });
        }
        before
    }
}

struct Rig {
    feed: Arc<Feed>,
    register: FxRegister,
    page: PageProducer<Fake>,
    at: Instant,
}

fn taps() -> DecodeTaps {
    DecodeTaps {
        preview: PreviewTap::new(Default::default(), "t".into()),
        stream: StreamTap::new("t".into(), 0),
    }
}

fn part(end_ms: u64) -> Part {
    Part {
        trim: Trim {
            start_ms: None,
            end_ms: Some(end_ms),
        },
        still: true,
        item: Some(1),
        place: Place::Fit,
        ..Part::default()
    }
}

fn feed() -> Arc<Feed> {
    let feed = Arc::new(Feed::default());
    feed.textures(TextureSet {
        set: 1,
        width: 4,
        height: 2,
        pixels: Pixels::Bgra8,
        adapter: 1,
        textures: vec![0, 1],
    });
    feed
}

fn show(feed: &Feed, number: i64) {
    assert!(feed.picture(Told {
        set: 1,
        slot: 0,
        at_100ns: number,
    }));
}

/// `ms` of one steady level.
fn sound(feed: &Feed, ms: usize, level: f32) {
    feed.sound(Sound {
        page: Page { id: 1, run: 1 },
        at_100ns: 0,
        samples: vec![level; ms * 96],
    });
}

fn rig_of(feed: Arc<Feed>, change: impl FnOnce(&mut PageInput)) -> Rig {
    let mut input = PageInput {
        feed: feed.clone(),
        start_ms: 0,
        part: part(STILL_MS),
        from_black_ms: 0,
        kept: None,
    };
    change(&mut input);
    let register = FxRegister::default();
    let pictures = Fake {
        feed: feed.clone(),
        newest: None,
    };
    let mut page = PageProducer::new(input, pictures, register.slot(7), taps());
    // As [`run`] does until there is one.
    page.look();
    Rig {
        page,
        feed,
        register,
        at: Instant::now(),
    }
}

impl Rig {
    fn next(&mut self) -> QueuedFrame {
        self.at += Duration::from_micros(33_333);
        self.page.next_item(self.at).expect("an item")
    }

    /// The first byte of the picture and the loudest sample.
    fn step(&mut self) -> (u8, f32) {
        let (frame, _, _) = self.next();
        (luma(&frame), peak(&frame))
    }
}

fn luma(frame: &PacedFrame) -> u8 {
    match &frame.video {
        Picture::Cpu(nv12) => nv12[0],
        Picture::Gpu(_) => panic!("a page's picture is in memory"),
    }
}

fn peak(frame: &PacedFrame) -> f32 {
    let data = &frame.audio[0].data;
    data.iter().fold(0.0, |max, x| x.abs().max(max))
}

#[test]
fn an_item_per_slot_with_its_time_and_its_sound() {
    let feed = feed();
    feed.open();
    show(&feed, 50);
    let mut rig = rig_of(feed, |i| i.start_ms = 400);
    for k in 0..90u64 {
        let (frame, at_ms, ended) = rig.next();
        assert_eq!(at_ms, 400 + k * 1000 / 30);
        assert_eq!(frame.pts_ns, (k * 1_000_000_000 / 30) as i64);
        assert_eq!((frame.width, frame.height, frame.stride), (4, 2, 4));
        let [audio] = &frame.audio[..] else {
            panic!("one block");
        };
        assert_eq!(audio.data.len(), 3200);
        assert_eq!((audio.channels, audio.sample_rate), (2, 48_000));
        assert_eq!(audio.timecode_100ns, Some((k * 10_000_000 / 30) as i64));
        assert!(!ended);
    }
}

#[test]
fn the_picture_is_as_late_as_the_sound() {
    let feed = feed();
    feed.open();
    // What was heard by nobody before the item is not played now.
    sound(&feed, 500, 0.9);
    show(&feed, 100);
    let mut rig = rig_of(feed.clone(), |_| {});
    let (mut pictures, mut loud) = (vec![], vec![]);
    for k in 0..60 {
        // At slot 30 the page turns bright and begins to sound.
        if k >= 30 {
            show(&feed, 200);
        }
        sound(
            &feed,
            if k % 3 == 0 { 34 } else { 33 },
            if k >= 30 { 0.5 } else { 0.0 },
        );
        let (picture, peak) = rig.step();
        pictures.push(picture);
        loud.push(peak > 0.1);
    }
    let first = |of: &dyn Fn(usize) -> bool| (0..60).find(|&k| of(k)).unwrap();
    let bright = first(&|k| pictures[k] == 200);
    let heard = first(&|k| loud[k]);
    // And the one it is read in: the host's sound is on its way as long.
    assert_eq!(bright, 34, "the buffer's three slots");
    assert_eq!(heard, 33);
    assert_eq!(pictures[..34], [100; 34]);
    assert!(loud[heard..].iter().all(|l| *l), "without a gap");
}

#[test]
fn the_line_is_as_long_as_the_sound_is_late() {
    assert_eq!(line_slots(3.0, 0), 3);
    assert_eq!(line_slots(2.75, 2), 2, "it stays while it nearly fits");
    assert_eq!(line_slots(2.8, 2), 3);
    assert_eq!(line_slots(1.2, 2), 1);
    assert_eq!(line_slots(0.0, 5), 0);
    assert_eq!(line_slots(15.0, 2), LINE_MAX);
    assert_eq!(line_slots(40.0, 2), LINE_MAX);
    assert_eq!(SOUND_MOST_S * FPS as f64, LINE_MAX as f64);
}

#[test]
fn a_stopped_video_starts_again_with_the_short_buffer() {
    let feed = feed();
    feed.open();
    show(&feed, 1);
    let mut rig = rig_of(feed.clone(), |_| {});
    let play = |rig: &mut Rig, slots: usize, on: bool| {
        (0..slots)
            .map(|_| {
                if on {
                    sound(&rig.feed, 34, 0.5);
                }
                rig.step().1 > 0.1
            })
            .collect::<Vec<_>>()
    };
    let first = play(&mut rig, 60, true);
    let after = first.iter().position(|l| *l).unwrap();
    for _ in 0..3 {
        let end = play(&mut rig, 60, false);
        assert!(end[8..].iter().all(|l| !l), "it runs out and is silent");
        assert_eq!(rig.page.sound.stage.target_s(), SOUND_TARGET_S);
        let again = play(&mut rig, 60, true);
        assert_eq!(again.iter().position(|l| *l), Some(after));
    }
    // A stall is another thing: the buffer grows and the lips follow.
    play(&mut rig, 7, false);
    let back = play(&mut rig, 60, true);
    assert!(rig.page.sound.stage.target_s() > SOUND_TARGET_S);
    assert!(rig.page.wait > 2 && back.last() == Some(&true));
    // However it stalls, the sound is never later than the pictures can be.
    for _ in 0..6 {
        play(&mut rig, 8, false);
        play(&mut rig, 60, true);
    }
    assert_eq!(rig.page.sound.stage.target_s(), 0.5);
    assert_eq!(rig.page.wait, LINE_MAX);
}

#[test]
fn after_a_pause_the_sound_of_the_meantime_is_not_played() {
    let feed = feed();
    feed.open();
    show(&feed, 1);
    let mut rig = rig_of(feed.clone(), |_| {});
    for _ in 0..20 {
        sound(&feed, 34, 0.25);
        rig.step();
    }
    sound(&feed, 900, 1.0);
    rig.at += Duration::from_secs(9);
    let mut worst = 0.0f32;
    for _ in 0..20 {
        worst = worst.max(rig.step().1);
        sound(&feed, 34, 0.25);
    }
    assert!((0.2..0.3).contains(&worst), "{worst}");
}

#[test]
fn only_a_gap_longer_than_its_bound_drops_the_sound() {
    for (more, dropped) in [(Duration::ZERO, false), (Duration::from_nanos(1), true)] {
        let feed = feed();
        feed.open();
        show(&feed, 1);
        let mut rig = rig_of(feed.clone(), |_| {});
        rig.step();
        sound(&feed, 200, 0.25);
        rig.at += GAP + more;
        rig.page.next_item(rig.at).expect("an item");
        let peaks: Vec<f32> = (0..20).map(|_| rig.step().1).collect();
        let heard = peaks.iter().any(|p| *p > 0.1);
        assert_eq!(heard, !dropped, "{more:?}: {peaks:?}");
    }
}

#[test]
fn a_sound_starts_anew_after_the_quiet_slots_and_keeps_its_time() {
    let feed = feed();
    feed.open();
    let mut page = PageSound::new(&feed, FxRegister::default().slot(7));
    feed.sound(Sound {
        page: Page { id: 1, run: 1 },
        at_100ns: 500_000,
        samples: vec![0.5; 96],
    });
    // 1 ms of sound: too little to play.
    page.block(0, &feed);
    assert_eq!(page.playout.ts_at(page.playout.consumed()), Some(50_000));
    let first = page.epoch;
    page.block(QUIET_SLOTS, &feed);
    assert_eq!(page.epoch, first, "it may still come");
    page.block(QUIET_SLOTS + 1, &feed);
    assert_eq!(page.epoch, first + 1);
    assert_eq!(page.playout.frames(), 0);
}

#[test]
fn both_volumes_reach_the_sound_without_a_jump() {
    let feed = feed();
    feed.open();
    show(&feed, 1);
    feed.set_gain(-6.0);
    let mut rig = rig_of(feed.clone(), |_| {});
    let run = |rig: &mut Rig| {
        let mut last = None;
        let mut jump = 0.0f32;
        for _ in 0..30 {
            sound(&rig.feed, 34, 0.5);
            let (frame, _, _) = rig.next();
            let left = frame.audio[0].data.iter().step_by(2);
            for x in left {
                if let Some(last) = last {
                    jump = jump.max(f32::abs(x - last));
                }
                last = Some(*x);
            }
        }
        (last.unwrap(), jump)
    };
    let near = |a: f32, b: f32| (a - b).abs() < 0.01;
    assert!(near(run(&mut rig).0, 0.25));
    feed.set_gain(0.0);
    let (level, jump) = run(&mut rig);
    assert!(near(level, 0.5) && jump < 0.02, "{level} {jump}");
    rig.register.set(7, volume(-12.0));
    let (level, jump) = run(&mut rig);
    assert!(near(level, 0.125) && jump < 0.02, "{level} {jump}");
}

#[test]
fn a_page_that_is_not_there_leaves_the_picture_before_it() {
    let kept = Held {
        width: 2,
        height: 2,
        stride: 2,
        video: SharedFrame::new(vec![77; 6]).into(),
    };
    let feed = feed();
    let mut rig = rig_of(feed.clone(), |i| i.kept = Some(kept));
    assert!(!rig.page.look());
    // Not there yet: neither its picture nor its sound.
    show(&feed, 120);
    for _ in 0..20 {
        sound(&feed, 34, 0.5);
        assert_eq!(rig.step(), (77, 0.0));
    }
    assert_eq!(rig.page.position_ms(), 666, "its time runs");
    assert!(rig.page.input.kept.is_some());
    feed.open();
    assert_eq!(rig.step().0, 77, "it is read meanwhile");
    assert_eq!(rig.step().0, 120);
    assert!(rig.page.input.kept.is_none(), "given back");
    // It crashes and is loaded again: its last picture stands meanwhile.
    feed.hold();
    show(&feed, 0);
    for _ in 0..20 {
        assert_eq!(rig.step().0, 120);
    }
    feed.end();
    assert_eq!(rig.step().0, 120);
    // Nothing before it: black.
    let mut rig = rig_of(self::feed(), |_| {});
    let (frame, _, _) = rig.next();
    assert_eq!((frame.width, frame.height, luma(&frame)), (1920, 1080, 16));
}

#[test]
fn the_slideshow_ends_it_and_a_tap_does_not() {
    let feed = feed();
    feed.open();
    show(&feed, 5);
    let mut rig = rig_of(feed.clone(), |i| i.part = part(1_000));
    for _ in 0..30 {
        rig.next();
    }
    assert!(rig.page.next_item(rig.at).is_none());
    // Taken back into its time, it goes on.
    rig.page.seek(500, 3);
    assert_eq!(rig.page.epoch(), 3);
    let (frame, at_ms, _) = rig.next();
    assert_eq!((frame.pts_ns, at_ms), (0, 500));
    let mut rig = rig_of(feed, |i| i.start_ms = STILL_MS);
    rig.next();
}

#[test]
fn it_fades_in_from_black() {
    let feed = feed();
    feed.open();
    show(&feed, 216);
    let mut rig = rig_of(feed, |i| {
        i.start_ms = 5_000;
        i.from_black_ms = 1_000;
    });
    let seen: Vec<u8> = (0..32).map(|_| rig.step().0).collect();
    assert_eq!(seen[0], 16);
    assert!((110..=122).contains(&seen[15]), "{seen:?}");
    assert!(seen.is_sorted());
    assert_eq!(seen[31], 216);
}

/// A wait for the first picture that no slow machine reaches.
const LONG_WAIT: Duration = Duration::from_secs(60);

/// The body of the producer's thread, against the real queue.
#[test]
fn the_thread_fills_the_queue_until_it_is_stopped() {
    let feed = feed();
    let rig = rig_of(feed.clone(), |i| i.part = part(200));
    let queue = Arc::new(SharedQueue::new(PAGE_QUEUE_BOUND));
    let (open_tx, open_rx) = crossbeam_channel::bounded(1);
    let (seek_tx, seek_rx) = crossbeam_channel::unbounded();
    let q = queue.clone();
    let page = rig.page;
    let thread = std::thread::spawn(move || {
        run(page, &q, &open_tx, LONG_WAIT, |ms| {
            seek_tx.send(ms).unwrap();
        });
    });
    let wait = Duration::from_secs(5);
    assert_eq!(open_rx.recv_timeout(wait), Ok(Ok((200, 30.0, 0))));
    std::thread::sleep(Duration::from_millis(50));
    assert!(!queue.is_primed(), "the switch waits for the page");
    show(&feed, 9);
    feed.open();
    let mut pop = || {
        let end = Instant::now() + wait;
        loop {
            if let Some(item) = queue.consumer_pop() {
                return Some(item);
            }
            if queue.is_drained() {
                return None;
            }
            assert!(Instant::now() < end, "nothing came");
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    let items: Vec<_> = std::iter::from_fn(&mut pop).collect();
    assert_eq!(items.len(), 6);
    assert_eq!(luma(&items[0].0), 9);
    queue.request_seek(150);
    assert_eq!(seek_rx.recv_timeout(wait), Ok(150));
    assert_eq!(pop().unwrap().1, 150);
    queue.stop();
    thread.join().unwrap();
}

/// Sound from before the first picture would start at once and run dry while
/// the queue fills.
#[test]
fn the_sound_from_before_the_first_picture_is_left_out() {
    let feed = feed();
    let rig = rig_of(feed.clone(), |_| {});
    let queue = Arc::new(SharedQueue::new(PAGE_QUEUE_BOUND));
    let (open_tx, _open_rx) = crossbeam_channel::bounded(1);
    sound(&feed, 120, 0.5);
    show(&feed, 9);
    feed.open();
    let (q, page) = (queue.clone(), rig.page);
    let thread = std::thread::spawn(move || run(page, &q, &open_tx, LONG_WAIT, |_| {}));
    let end = Instant::now() + LONG_WAIT / 2;
    let mut peaks = Vec::new();
    while peaks.len() < 4 {
        peaks.extend(queue.consumer_pop().map(|item| peak(&item.0)));
        assert!(Instant::now() < end, "nothing came");
        std::thread::sleep(Duration::from_millis(1));
    }
    queue.stop();
    thread.join().unwrap();
    assert_eq!(peaks, [0.0; 4]);
}

#[test]
fn a_page_without_a_picture_goes_on_after_the_wait() {
    let rig = rig_of(feed(), |_| {});
    let queue = Arc::new(SharedQueue::new(PAGE_QUEUE_BOUND));
    let (open_tx, _open_rx) = crossbeam_channel::bounded(1);
    let (q, page) = (queue.clone(), rig.page);
    let wait = Duration::from_millis(20);
    let thread = std::thread::spawn(move || run(page, &q, &open_tx, wait, |_| {}));
    let end = Instant::now() + LONG_WAIT / 2;
    while queue.consumer_pop().is_none() {
        assert!(Instant::now() < end, "nothing came");
        std::thread::sleep(Duration::from_millis(1));
    }
    queue.stop();
    thread.join().unwrap();
}

#[test]
fn a_stop_ends_the_wait_for_the_first_picture() {
    let rig = rig_of(feed(), |_| {});
    let queue = SharedQueue::new(PAGE_QUEUE_BOUND);
    let (open_tx, _open_rx) = crossbeam_channel::bounded(1);
    queue.stop();
    let start = Instant::now();
    run(rig.page, &queue, &open_tx, LONG_WAIT, |_| {});
    assert!(start.elapsed() < LONG_WAIT / 2);
}

#[derive(Default)]
struct Out {
    pictures: Vec<u8>,
    sound: Vec<f32>,
}

impl PacedSink for Out {
    fn emit(&mut self, video: &PacedFrame, audio: &[AudioFrame], _: i64, _: i64) {
        self.pictures.push(luma(video));
        for a in audio {
            self.sound.extend(&a.data);
        }
    }
}

/// Through the program's own pacer: each picture once, the sound whole.
#[test]
fn the_pacer_shows_each_picture_once_and_plays_every_sample() {
    let feed = feed();
    feed.open();
    let (wall, clock) = WallClock::settable(0);
    let mut pacer = Pacer::with_wallclock(30, true, wall);
    clock.set(0);
    pacer.anchor();
    let mut rig = rig_of(feed.clone(), |_| {});
    let mut out = Out::default();
    let mut number = 0;
    for k in 1..=200i64 {
        clock.set(k * 10_000_000 / 30);
        pacer.service(
            || {
                number += 1;
                show(&feed, number % 200 + 20);
                sound(&feed, if number % 3 == 0 { 34 } else { 33 }, 0.5);
                Some(rig.next().0)
            },
            &mut out,
        );
    }
    let steps = out.pictures.windows(2).skip(5);
    let next = |x: u8| (i64::from(x) - 20 + 1) % 200 + 20;
    let odd = steps.filter(|w| next(w[0]) != i64::from(w[1])).count();
    assert!(odd <= 1, "{:?}", out.pictures);
    let loud = out.sound.iter().position(|x| *x > 0.4);
    let from = loud.unwrap_or_else(|| panic!("silent: {:?}", pacer.audio_stats()));
    assert!(from < 3200 * 6, "sound from slot {}", from / 3200);
    // Past its fade in, no sample is missing.
    let played = &out.sound[from + 480..];
    let gap = played.iter().position(|x| (x - 0.5).abs() > 0.02);
    assert_eq!(gap, None, "{:?}", pacer.audio_stats());
}
