use std::io::Read as _;
use std::net::TcpStream;

use super::*;
use crate::screen_share::phone::feed::FeedCounts;
use crate::screen_share::phone::h264_depay::DepayCounts;

const LAN: Ipv4Addr = Ipv4Addr::new(10, 77, 9, 21);

fn wanted(enabled: bool, pin: &str) -> Wanted {
    Wanted {
        enabled,
        name: "SongPlayer".into(),
        pin: pin.into(),
    }
}

#[test]
fn the_door_opens_on_the_lan_address_only_and_only_with_a_pin() {
    let door = Door {
        ip: LAN,
        pin: "4711".into(),
    };
    assert_eq!(wanted_door(&wanted(true, "4711"), Some(LAN)), Some(door));
    assert_eq!(wanted_door(&wanted(false, "4711"), Some(LAN)), None);
    assert_eq!(wanted_door(&wanted(true, ""), Some(LAN)), None);
    assert_eq!(wanted_door(&wanted(true, "4711"), None), None);
}

#[test]
fn a_place_is_free_again_when_its_phone_left() {
    let open = Arc::new(AtomicUsize::new(0));
    let mut seats: Vec<_> = (0..MAX_PHONES).map(|_| Seat::take(&open)).collect();
    assert!(seats.iter().all(Option::is_some));
    assert!(Seat::take(&open).is_none());
    assert!(Seat::take(&open).is_none(), "a refused one holds no place");
    seats.pop();
    assert!(Seat::take(&open).is_some());
}

/// Phones are served while the door is open; closing it hangs up on them.
#[test]
fn the_listener_serves_phones_until_it_is_told_to_stop() {
    let phones = Arc::new(Phones::default());
    let at = SocketAddr::from(([127, 0, 0, 1], 0));
    let shared = Arc::new(ShareShared::default());
    let at = listen(at, shared, phones.clone(), "4711".into(), || 0).unwrap();
    let mut held: Vec<TcpStream> = (0..=MAX_PHONES)
        .map(|_| {
            let s = TcpStream::connect(at).unwrap();
            s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
            s
        })
        .collect();
    let mut byte = [0u8];
    let one_too_many = held.pop().unwrap().read(&mut byte);
    assert!(
        matches!(one_too_many, Ok(0))
            || one_too_many.is_err_and(|e| { e.kind() == std::io::ErrorKind::ConnectionReset })
    );
    let served = || phones.counts.lock().unwrap().connections;
    let from = std::time::Instant::now();
    while served() < MAX_PHONES as u64 && from.elapsed() < Duration::from_secs(20) {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(served(), MAX_PHONES as u64);
    phones.stop.store(true, Ordering::Relaxed);
    for mut s in held {
        assert_eq!(s.read(&mut byte).unwrap(), 0, "hung up");
    }
}

#[test]
fn the_status_names_every_count_and_the_address() {
    let c = Counts {
        connections: 1,
        wrong_pins: 2,
        bad_sound: 3,
        feed: FeedCounts {
            video_packets: 4,
            audio_packets: 5,
            bad_packets: 6,
            filled_frames: 7,
            stale_frames: 8,
            relays: 9,
            ..FeedCounts::default()
        },
        depay: DepayCounts {
            units: 10,
            broken: 11,
            ..DepayCounts::default()
        },
    };
    let door = Door {
        ip: LAN,
        pin: "4711".into(),
    };
    let s = status_of(true, Some(&door), None, &c);
    let want = RtspStatus {
        enabled: true,
        address: Some("rtsp://tv:4711@10.77.9.21:8554/tv".into()),
        reason: None,
        connections: 1,
        wrong_pins: 2,
        video_packets: 4,
        audio_packets: 5,
        bad_packets: 9,
        units: 10,
        broken_units: 11,
        filled_frames: 7,
        stale_frames: 8,
        relays: 9,
    };
    assert_eq!(s, want);
    let s = status_of(true, None, Some("why"), &Counts::default());
    assert_eq!((s.address, s.reason.as_deref()), (None, Some("why")));
}
