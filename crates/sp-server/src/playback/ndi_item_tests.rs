//! #415: an NDI item's receiver over the mock SDK: 24×20 pictures whose luma is
//! their number, so 16×16 can be cut out of them.

use sp_ndi::FoundSource;
use sp_ndi::test_util::{MockNdiReceiveBackend, MockNdiSourceFinder, MockVideoFrame};

use super::*;
use crate::dante_guard::Cidr;
use crate::playback::ndi_discover::At;
use crate::playback::ndi_runtime::follow::{EpochNow, Open, SpanFollow};
use crate::playback::ndi_runtime::link::NdiLink;
use crate::playback::page_pictures::Look;

const SLOT: Duration = Duration::from_micros(33_333);

/// Luma `number` + the pixel's row, the chroma 100 and 200.
fn frame(number: u8) -> MockVideoFrame {
    let row = |y: u8| [100, number + y, 200, number + y].repeat(12);
    MockVideoFrame {
        xres: 24,
        yres: 20,
        four_cc: FOURCC_UYVY,
        frame_rate_n: 30,
        frame_rate_d: 1,
        frame_format_type: FRAME_FORMAT_TYPE_PROGRESSIVE,
        timecode: i64::from(number),
        line_stride: 48,
        data: (0..20).flat_map(row).collect(),
    }
}

fn mock(frames: Vec<MockVideoFrame>, schedule: &[Option<usize>]) -> Arc<MockNdiReceiveBackend> {
    let mock = Arc::new(MockNdiReceiveBackend::default());
    mock.set_connections(1);
    mock.set_video_frames(frames);
    mock.set_video_schedule(schedule.to_vec());
    mock.set_audio(vec![0.25; 9_600], 2, 4_800, 4_800 * 4);
    mock
}

fn settings() -> NdiItem {
    NdiItem {
        source: "A (x)".to_string(),
        gain_db: -3.0,
        ..NdiItem::default()
    }
}

fn live() -> LiveNdi {
    LiveNdi::new(7, settings(), None)
}

fn receiving<'a>(live: &'a LiveNdi, mock: &Arc<MockNdiReceiveBackend>) -> Receiving<'a> {
    let mut receiving = Receiving::new(live, Place::Fill, None);
    receiving.backend = Some(mock.clone());
    receiving
}

fn made(mock: &MockNdiReceiveBackend) -> Vec<String> {
    let calls = mock.calls().into_iter();
    calls.filter(|c| c.starts_with("recv_")).collect()
}

fn bytes(held: &Held) -> &SharedFrame {
    match &held.video {
        Picture::Cpu(bytes) => bytes,
        Picture::Gpu(_) => panic!("on the card"),
    }
}

#[test]
fn each_new_picture_is_given_once() {
    let mock = mock(
        vec![frame(1), frame(40)],
        &[None, Some(0), Some(0), Some(1), None],
    );
    let live = live();
    assert_eq!(
        (live.shows(), live.feed().is_open()),
        (Shows::Waiting, true)
    );
    assert_eq!(live.feed().gain_db(), -3.0);
    let mut receiving = receiving(&live, &mock);
    let now = Instant::now();
    assert!(receiving.answer(now).0.is_none(), "none came yet");
    assert_eq!(live.shows(), Shows::Waiting);
    let held = receiving.answer(now).0.unwrap();
    assert_eq!((held.width, held.height, held.stride), (24, 20, 24));
    let first = bytes(&held);
    assert_eq!(first.place(), Place::Fill);
    assert_eq!((first[0], first[24], first[23]), (1, 2, 1));
    assert_eq!((first[480], first[481]), (100, 200));
    assert_eq!(first.len(), 720);
    assert_eq!(live.shows(), Shows::Picture);
    assert!(receiving.answer(now).0.is_none(), "the same one");
    assert_eq!(bytes(&receiving.answer(now).0.unwrap())[0], 40);
    assert!(receiving.answer(now).0.is_none());
    assert_eq!(live.shows(), Shows::Picture, "the last one stands");
    drop(receiving);
    assert_eq!((mock.outstanding_video(), mock.outstanding_audio()), (0, 0));
    assert_eq!(
        made(&mock),
        ["recv_create(A (x),SongPlayer)", "recv_destroy(1)"]
    );
}

#[test]
fn a_change_of_the_cut_shows_at_once() {
    let mock = mock(vec![frame(1)], &[Some(0)]);
    let live = live();
    let mut receiving = receiving(&live, &mock);
    let now = Instant::now();
    receiving.answer(now);
    live.set(NdiItem {
        crop_left: 6,
        crop_top: 2,
        crop_right: 2,
        crop_bottom: 2,
        gain_db: 2.0,
        ..settings()
    });
    assert_eq!(live.feed().gain_db(), 2.0);
    let held = receiving.answer(now).0.expect("the same picture, cut");
    assert_eq!((held.width, held.height), (16, 16));
    let cut = bytes(&held);
    assert_eq!((cut[0], cut[16 * 15], cut.len()), (3, 18, 384));
    assert_eq!((cut[256], cut[257]), (100, 200));
    assert_eq!(made(&mock).len(), 1, "the receiver stays");
}

/// NDI is never received over the Dante network (the owner's ruling on #357).
#[test]
fn a_source_on_the_dante_network_is_not_received() {
    let mock = mock(vec![frame(1)], &[Some(0)]);
    let finder = MockNdiSourceFinder::default();
    let listed = Arc::new(NdiDiscover::default());
    let at = At {
        mono_ms: 0,
        utc_ms: 0,
    };
    listed.begin("PC (SP-program)".to_string(), at);
    let dante = [Cidr::parse("10.77.7.0/24").unwrap()];
    let list = |url: &str| {
        finder.set_sources(vec![FoundSource {
            name: "A (x)".to_string(),
            url: url.to_string(),
        }]);
        listed.poll(&finder, &dante, || at);
    };
    let live = live().listed_by(Some(listed.clone()));
    let mut receiving = receiving(&live, &mock);
    let now = Instant::now();
    list("10.77.7.5:5961");
    assert!(receiving.answer(now).0.is_none());
    assert_eq!((live.shows(), made(&mock).len()), (Shows::Dante, 0));
    list("10.77.9.5:5961");
    assert!(receiving.answer(now).0.is_some());
    assert_eq!(live.shows(), Shows::Picture);
    // It moves there while it is received.
    list("10.77.7.5:5961");
    assert!(receiving.answer(now).0.is_none());
    assert_eq!(live.shows(), Shows::Dante);
    assert_eq!(
        made(&mock),
        ["recv_create(A (x),SongPlayer)", "recv_destroy(1)"]
    );
}

#[test]
fn another_source_gets_its_own_receiver() {
    let mock = mock(vec![frame(1)], &[Some(0)]);
    let live = live();
    let mut receiving = receiving(&live, &mock);
    let now = Instant::now();
    receiving.answer(now);
    live.set(NdiItem {
        source: "B (y)".to_string(),
        ..settings()
    });
    let picture = receiving.answer(now).0;
    assert!(picture.is_some(), "never taken for the other's last one");
    let calls = [
        "recv_create(A (x),SongPlayer)",
        "recv_destroy(1)",
        "recv_create(B (y),SongPlayer)",
    ];
    assert_eq!(made(&mock), calls);
}

#[test]
fn an_odd_or_a_uyva_picture_is_read_and_others_are_told() {
    let odd = MockVideoFrame {
        yres: 19,
        four_cc: FOURCC_UYVA,
        frame_format_type: FRAME_FORMAT_TYPE_INTERLEAVED,
        ..frame(1)
    };
    let field = MockVideoFrame {
        // A single field.
        frame_format_type: 2,
        ..frame(2)
    };
    let bgra = MockVideoFrame {
        four_cc: u32::from_le_bytes(*b"BGRA"),
        ..frame(3)
    };
    let frames = vec![odd, field, frame(4), bgra];
    let mock = mock(frames, &[Some(0), Some(1), Some(2), Some(3)]);
    let live = live();
    let mut receiving = receiving(&live, &mock);
    let now = Instant::now();
    let held = receiving.answer(now).0.unwrap();
    assert_eq!((held.width, held.height), (24, 18));
    assert!(receiving.answer(now).0.is_none());
    assert_eq!(live.shows(), Shows::Unreadable);
    assert!(receiving.answer(now).0.is_some());
    assert_eq!(live.shows(), Shows::Picture);
    assert!(receiving.answer(now).0.is_none());
    assert_eq!(live.shows(), Shows::Unreadable);
}

#[test]
fn a_computer_that_is_away_gives_nothing() {
    let mock = mock(vec![frame(1)], &[Some(0)]);
    let live = live();
    let mut receiving = receiving(&live, &mock);
    let now = Instant::now();
    receiving.answer(now);
    mock.set_connections(0);
    let (picture, sound) = receiving.answer(now + SLOT);
    assert!(picture.is_none() && sound.is_none());
    assert_eq!(live.shows(), Shows::Waiting);
}

#[test]
fn a_vban_stream_takes_the_place_of_ndis_sound() {
    let mock = mock(vec![frame(1)], &[Some(0)]);
    let live = live();
    let vban = sp_core::ndi_item::VbanSound {
        stream: "cg".to_string(),
        from: String::new(),
        port: 6_980,
    };
    live.set(NdiItem {
        vban: Some(vban.clone()),
        ..settings()
    });
    let mut receiving = receiving(&live, &mock);
    let now = Instant::now();
    let (picture, sound) = receiving.answer(now);
    assert!(picture.is_some() && sound.is_none());
    assert!(receiving.answer(now + SLOT).1.is_none());

    // Without a source: one black picture, and no receiver.
    let vbans = NdiItem {
        source: String::new(),
        vban: Some(vban),
        ..settings()
    };
    live.set(vbans.clone());
    let held = receiving.answer(now).0.expect("black");
    let picture = bytes(&held);
    assert_eq!((held.width, held.height, picture[0]), (1920, 1080, 16));
    assert_eq!(live.shows(), Shows::Picture);
    assert!(receiving.answer(now).0.is_none(), "it stands");
    assert_eq!(made(&mock).last().unwrap(), "recv_destroy(1)");

    live.set(settings());
    receiving.answer(now);
    let (picture, sound) = receiving.answer(now + SLOT);
    assert!(picture.is_none() && sound.is_some(), "NDI's own again");
    assert!(!live.is_quiet(now), "NDI's sound is not watched");
    live.set(vbans.clone());
    assert!(live.is_quiet(now), "none came yet");
    let packet = [
        &b"VBAN\x03\x00\x01\x01cg"[..],
        &[0; 18],
        &[0, 0x40, 0, 0xc0],
    ]
    .concat();
    let from = std::net::Ipv4Addr::LOCALHOST;
    live.feed().take_sound();
    live.packet(6_981, &packet, from, now);
    assert!(live.is_quiet(now), "another port's");
    live.packet(6_980, &packet, from, now);
    assert!(!live.is_quiet(now));
    assert_eq!(live.feed().take_sound(), [(0, vec![0.5, -0.5])]);
    let mut louder = live.settings();
    louder.gain_db = 3.0;
    live.set(louder);
    assert!(!live.is_quiet(now), "the same stream");
    live.set(settings());
    live.set(vbans);
    assert!(live.is_quiet(now), "a stream set anew");
    live.set(NdiItem {
        dante: true,
        ..settings()
    });
    assert!(live.is_quiet(now), "no Dante device runs here");
}

/// A sender of a still picture gives the same one when it is back.
#[test]
fn the_same_picture_after_a_break_is_shown_again() {
    let mock = mock(vec![frame(1)], &[Some(0)]);
    let live = live();
    let mut receiving = receiving(&live, &mock);
    let now = Instant::now();
    receiving.answer(now);
    mock.set_connections(0);
    receiving.answer(now);
    mock.set_connections(1);
    assert!(receiving.answer(now).0.is_some());
    assert_eq!(live.shows(), Shows::Picture);
}

#[test]
fn an_item_nobody_asks_for_lets_its_receiver_go() {
    let mock = mock(vec![frame(1)], &[Some(0)]);
    let live = live();
    let mut receiving = receiving(&live, &mock);
    let now = Instant::now();
    receiving.answer(now);
    receiving.rest(LET_GO - Duration::from_millis(1));
    assert_eq!(made(&mock).len(), 1);
    receiving.rest(LET_GO);
    assert_eq!(made(&mock).last().unwrap(), "recv_destroy(1)");
    assert!(receiving.answer(now).0.is_some(), "asked for again");
}

/// #357: a paused item asks for nothing, and its receiver must not keep the
/// NDI runtime that is let go.
#[test]
fn a_paused_item_lets_the_ndi_runtime_go() {
    let mock = mock(vec![frame(1)], &[Some(0)]);
    let link = Arc::new(NdiLink::<()>::new());
    let reader = link.clone();
    let epoch: EpochNow = Arc::new(move || reader.epoch());
    let (spans, backend) = (link.clone(), mock.clone());
    let open: Open<Arc<dyn NdiReceiveBackend>> = Arc::new(move |after| {
        let (epoch, _span) = spans.wait_runtime(after)?;
        let backend: Arc<dyn NdiReceiveBackend> = backend.clone();
        Some((epoch, backend))
    });
    let follow = SpanFollow::new(epoch, open, "ndi-item-open");
    let live = Arc::new(live());
    let mut pictures = Pictures::by("ndi-item-test", move |shared| {
        receive(shared, &live, Place::Fit, Some(follow));
    });
    link.publish(Arc::new(()));
    let end = Instant::now() + Duration::from_secs(10);
    while pictures.newest().is_none() {
        assert!(Instant::now() < end, "no picture");
        std::thread::sleep(Duration::from_millis(2));
    }
    // The last ask is answered before the runtime goes.
    std::thread::sleep(Duration::from_millis(100));
    link.drain();
    // This test's and the opener's stay.
    while Arc::strong_count(&mock) > 2 {
        assert!(Instant::now() < end, "the runtime is held");
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(made(&mock).last().unwrap(), "recv_destroy(1)");
}

#[test]
fn the_sound_goes_by_the_time_that_passed() {
    let mock = mock(vec![frame(1)], &[Some(0)]);
    let live = live();
    let mut receiving = receiving(&live, &mock);
    let start = Instant::now();
    let mut sound = |ms| {
        let sound = receiving.answer(start + Duration::from_millis(ms)).1;
        sound.map(|(at, samples)| (at / 10_000, samples.len(), samples[0]))
    };
    assert_eq!(sound(0), None, "nothing passed yet");
    assert_eq!(sound(10), Some((0, 960, 0.25)));
    assert_eq!(sound(10), None);
    assert_eq!(sound(50), Some((10, 3_840, 0.25)));
    assert_eq!(sound(150), Some((50, 9_600, 0.25)));
    assert_eq!(sound(400), Some((300, 9_600, 0.25)), "the newest 0.1 s");
    assert_eq!(sound(420), Some((400, 1_920, 0.25)));
    let first = "framesync_capture_audio(2,48000,2,480)".to_string();
    assert!(mock.calls().contains(&first));
}

#[test]
fn a_failed_receiver_is_tried_again_after_a_while() {
    let mock = mock(vec![frame(1)], &[Some(0)]);
    mock.set_fail_create(true, false);
    let live = live();
    let mut receiving = receiving(&live, &mock);
    let now = Instant::now();
    receiving.answer(now);
    mock.set_fail_create(false, false);
    receiving.answer(now + RETRY - Duration::from_millis(1));
    assert_eq!(made(&mock).len(), 1);
    assert!(receiving.answer(now + RETRY).0.is_some());
    assert_eq!(made(&mock).len(), 2);
}

/// #357: the receiver and its backend go with the span, and the item gets its
/// pictures over the next one, through its thread and the producer's `Look`.
#[test]
fn it_follows_the_ndi_runtime() {
    let mocks = [
        mock(vec![frame(1)], &[Some(0)]),
        mock(vec![frame(9)], &[Some(0)]),
    ];
    let link = Arc::new(NdiLink::<usize>::new());
    let reader = link.clone();
    let epoch: EpochNow = Arc::new(move || reader.epoch());
    let (spans, backends) = (link.clone(), mocks.clone());
    let open: Open<Arc<dyn NdiReceiveBackend>> = Arc::new(move |after| {
        let (epoch, span) = spans.wait_runtime(after)?;
        let backend: Arc<dyn NdiReceiveBackend> = backends[*span].clone();
        Some((epoch, backend))
    });
    let follow = SpanFollow::new(epoch, open, "ndi-item-open");
    let live = Arc::new(live());
    let theirs = live.clone();
    let mut pictures = Pictures::by("ndi-item-test", move |shared| {
        receive(shared, &theirs, Place::Fit, Some(follow));
    });
    let mut luma_is = |want: u8| {
        let end = Instant::now() + Duration::from_secs(10);
        while pictures.newest().is_none_or(|held| bytes(&held)[0] != want) {
            assert!(Instant::now() < end, "no picture {want}");
            std::thread::sleep(Duration::from_millis(2));
        }
    };
    assert_eq!(live.shows(), Shows::Waiting);
    link.publish(Arc::new(0));
    luma_is(1);
    link.publish(Arc::new(1));
    luma_is(9);
    assert_eq!(made(&mocks[0]).last().unwrap(), "recv_destroy(1)");
    let end = Instant::now() + Duration::from_secs(10);
    while live.feed().take_sound().is_empty() {
        assert!(Instant::now() < end, "no sound");
        pictures.newest();
        std::thread::sleep(Duration::from_millis(2));
    }
    drop(pictures);
    while made(&mocks[1]).last().unwrap() != "recv_destroy(1)" {
        assert!(Instant::now() < end, "the receiver stays");
        std::thread::sleep(Duration::from_millis(2));
    }
}
