//! #279: the NDI feed (depth, take and drop-older, late pictures, the
//! coalesce), the stale rule (the 30-slot edge on both sides, before any
//! picture, the recovery) and the telemetry.
//! Wired via `#[cfg(test)] #[path = "ndi_feed_tests.rs"] mod tests;`.

use sp_core::genlock::{GENLOCK_GRID_FPS, grid_boundary_100ns};

use super::{
    BlackUyva, FeedCore, LateEvent, NDI_FEED_DEPTH, NDI_FEED_STALE_SLOTS, NDI_LATE_EVENTS, NdiFeed,
    Pushed, UYVY_BLACK_PAIR, black_uyva, readback_stale, uyva_len, wire_fourcc,
};
use crate::playback::frame_buf::SharedFrame;
use crate::playback::program_max::MAX_STAT_WINDOW;

/// A grid index of 2026: 1.76e9 s · 30.
const K0: i64 = 52_800_000_000;

/// The k-th grid boundary from `K0`.
fn b(k: i64) -> i64 {
    grid_boundary_100ns(K0 + k, GENLOCK_GRID_FPS)
}

/// A picture of its own allocation whose bytes name `k`.
fn pic(k: u8) -> SharedFrame {
    SharedFrame::new(vec![k; 8])
}

fn holds(got: Option<SharedFrame>, k: u8) -> bool {
    got.is_some_and(|p| p[..] == [k; 8])
}

#[test]
fn a_take_returns_its_stamps_picture_and_drops_every_older_one() {
    let mut feed = FeedCore::default();
    assert_eq!(feed.push(b(1), pic(1)), Pushed::Kept);
    assert_eq!(feed.push(b(2), pic(2)), Pushed::Kept);
    assert_eq!(feed.push(b(3), pic(3)), Pushed::Kept);
    assert!(holds(feed.take(b(2)), 2), "boundary 2's own picture");
    assert!(holds(feed.take(b(3)), 3), "a newer one stays");
    assert!(feed.take(b(1)).is_none(), "an older one went with the take");
}

#[test]
fn a_take_of_a_picture_that_never_came_drops_the_older_ones_too() {
    let mut feed = FeedCore::default();
    feed.push(b(1), pic(1));
    feed.push(b(3), pic(3));
    assert!(feed.take(b(2)).is_none(), "boundary 2 was never read back");
    assert!(holds(feed.take(b(3)), 3));
    assert!(feed.take(b(1)).is_none());
}

#[test]
fn the_feed_keeps_three_pictures_then_drops_the_oldest() {
    assert_eq!(NDI_FEED_DEPTH, 3);
    let mut feed = FeedCore::default();
    for k in 1..=3u8 {
        assert_eq!(feed.push(b(i64::from(k)), pic(k)), Pushed::Kept, "{k}");
    }
    assert_eq!(feed.coalesced, 0, "three fit");
    assert_eq!(feed.push(b(4), pic(4)), Pushed::Coalesced);
    assert_eq!(feed.push(b(5), pic(5)), Pushed::Coalesced);
    assert_eq!(feed.coalesced, 2);
    assert!(feed.take(b(2)).is_none(), "the oldest went first");
    for k in 3..=5u8 {
        assert!(holds(feed.take(b(i64::from(k))), k), "the newest stay: {k}");
    }
}

#[test]
fn a_picture_read_back_after_its_boundary_was_sent_is_late() {
    let mut feed = FeedCore::default();
    feed.push(b(1), pic(1));
    assert!(holds(feed.take(b(1)), 1));
    assert!(feed.take(b(2)).is_none(), "boundary 2 went out without it");
    assert_eq!(
        feed.push(b(2), pic(2)),
        Pushed::Late,
        "its boundary was served"
    );
    assert_eq!(feed.push(b(1), pic(1)), Pushed::Late, "an older one too");
    assert_eq!(feed.late, 2);
    assert_eq!(
        feed.push(b(3), pic(3)),
        Pushed::Kept,
        "the next one is on time"
    );
    assert!(holds(feed.take(b(3)), 3));
    assert_eq!(feed.late, 2);
}

#[test]
fn the_newest_stamp_is_the_last_picture_kept_never_a_late_one() {
    let mut feed = FeedCore::default();
    assert_eq!(feed.newest(), None);
    feed.push(b(1), pic(1));
    assert_eq!(feed.newest(), Some(b(1)));
    assert!(feed.take(b(4)).is_none());
    feed.push(b(3), pic(3));
    assert_eq!(
        feed.newest(),
        Some(b(1)),
        "a late picture never entered the feed: no sign of a fresh readback"
    );
    feed.push(b(5), pic(5));
    assert_eq!(feed.newest(), Some(b(5)), "an on-time one is");
}

/// The rule's 30-slot edge on both sides, with a picture and before any.
#[test]
fn the_readback_is_stale_more_than_30_slots_after_its_newest_picture() {
    assert_eq!(NDI_FEED_STALE_SLOTS, 30);
    let at = b(100);
    for behind in [-1, 0, 1, 30] {
        assert!(
            !readback_stale(Some(b(100 - behind)), b(0), at),
            "{behind} slots behind"
        );
        assert!(
            !readback_stale(None, b(100 - behind), at),
            "no picture yet, {behind} slots after the first boundary"
        );
    }
    assert!(readback_stale(Some(b(69)), b(100), at), "31 slots behind");
    assert!(readback_stale(None, b(69), at), "31 slots with no picture");
}

/// The feed says it per boundary served: a late picture does not end it, one
/// that came in time does.
#[test]
fn a_boundary_served_says_whether_the_readback_is_stale() {
    let feed = NdiFeed::default();
    assert!(!feed.stale(), "before any boundary");
    assert!(!feed.record_boundary(b(0), false), "the start");
    assert!(!feed.record_boundary(b(30), true));
    assert!(feed.record_boundary(b(31), true), "nothing ever came");
    assert!(feed.stale() && feed.status().stale);
    feed.take(b(31));
    assert_eq!(feed.push(b(31), pic(1)), Pushed::Late);
    assert!(feed.record_boundary(b(32), true), "a late one is none");
    feed.push(b(33), pic(2));
    assert!(!feed.record_boundary(b(33), false), "it came back");
    assert!(!feed.stale() && !feed.status().stale);
}

#[test]
fn the_wire_is_uyva_and_uyvy_while_the_alpha_is_off() {
    assert_eq!((wire_fourcc(true), wire_fourcc(false)), ("UYVA", "UYVY"));
}

#[test]
fn the_uyvy_black_is_limited_range_black_in_every_pair() {
    assert_eq!(UYVY_BLACK_PAIR, [128, 16, 128, 16]);
    let black = [0, 0, 0, 255];
    assert_eq!(
        sp_gpu::uyvy::pack_pair(black, black),
        UYVY_BLACK_PAIR,
        "the GPU pass's own conversion of a black pair (one rule)"
    );
    let black = black_uyva(6, 3);
    assert_eq!(black.len(), 6 * 3 * 3, "3 pairs a row, 3 rows, the alpha");
    let (uyvy, alpha) = black.split_at(6 * 3 * 2);
    assert!(uyvy.chunks(4).all(|pair| pair == UYVY_BLACK_PAIR));
    assert!(alpha.iter().all(|&a| a == 255), "#388: the black is opaque");
    assert_eq!(black_uyva(1920, 1080).len(), 1920 * 1080 * 3);
}

#[test]
fn a_uyva_picture_is_three_bytes_a_pixel() {
    assert_eq!(uyva_len(6, 3), 54);
    assert_eq!(uyva_len(1920, 1080), 6_220_800);
}

#[test]
fn the_uyvy_black_is_built_once_per_size() {
    let mut cache = BlackUyva::default();
    let first = cache.get(6, 3);
    assert!(cache.get(6, 3).ptr_eq(&first), "the same allocation again");
    let other = cache.get(8, 2);
    assert_eq!(other.len(), 8 * 2 * 3, "another size is built anew");
    assert!(!other.ptr_eq(&first));
}

#[test]
fn the_status_counts_what_both_threads_recorded() {
    let feed = NdiFeed::default();
    let fresh = feed.status();
    assert_eq!(
        (fresh.delay_slots, fresh.fourcc, fresh.stale),
        (1, "UYVA", false),
        "before any boundary"
    );
    assert_eq!(
        (fresh.repeats, fresh.readback_us_p99, fresh.uyvy_us_p99),
        (0, 0, 0)
    );
    feed.push(b(1), pic(1));
    assert!(holds(feed.take(b(1)), 1));
    feed.push(b(1), pic(1));
    for k in 2..=6u8 {
        feed.push(b(i64::from(k)), pic(k));
    }
    feed.record_boundary(b(1), false);
    feed.record_boundary(b(2), true);
    feed.record_boundary(b(3), true);
    feed.record_readback(700, Some(40));
    feed.record_readback(900, None);
    let status = feed.status();
    assert_eq!(
        (status.repeats, status.readback_late, status.feed_coalesced),
        (2, 1, 2),
        "two repeats, boundary 1 late, 2..=6 over a depth of 3"
    );
    assert_eq!(
        (status.readback_us_p99, status.uyvy_us_p99),
        (900, 40),
        "a readback with no pass time adds none"
    );
}

/// The windows keep the last `MAX_STAT_WINDOW` figures (MAX's window):
/// the oldest goes.
#[test]
fn the_readback_window_keeps_the_last_900() {
    assert_eq!(MAX_STAT_WINDOW, 900);
    let feed = NdiFeed::default();
    feed.record_readback(5_000, Some(5_000));
    feed.record_readback(1, Some(1));
    assert_eq!(
        feed.status().readback_us_p99,
        5_000,
        "two figures: the p99 is the larger"
    );
    for _ in 0..30 {
        feed.record_readback(9_000, Some(9_000));
    }
    for _ in 0..MAX_STAT_WINDOW - 30 {
        feed.record_readback(2, Some(2));
    }
    let status = feed.status();
    assert_eq!(
        (status.readback_us_p99, status.uyvy_us_p99),
        (9_000, 9_000),
        "the 30 large ones are still in the window"
    );
    for _ in 0..30 {
        feed.record_readback(3, Some(3));
    }
    let status = feed.status();
    assert_eq!(
        (status.readback_us_p99, status.uyvy_us_p99),
        (3, 3),
        "30 newer ones pushed them out"
    );
}

/// #279 gate 2: each late picture is kept as an event on the boundary line,
/// its stamp in ms and how many slots it trailed the boundary served.
#[test]
fn a_late_picture_is_kept_as_an_event_with_its_stamp_and_lag() {
    let mut feed = FeedCore::default();
    feed.push(b(1), pic(1));
    assert!(
        feed.take(b(3)).is_none(),
        "boundary 3 sent with no picture of its own"
    );
    assert_eq!(feed.push(b(2), pic(2)), Pushed::Late);
    assert_eq!(feed.push(b(3), pic(3)), Pushed::Late);
    assert_eq!(
        feed.late_events(),
        vec![
            LateEvent {
                utc_ms: b(2) / 10_000,
                behind_slots: 1,
                late_us: 0
            },
            LateEvent {
                utc_ms: b(3) / 10_000,
                behind_slots: 0,
                late_us: 0
            },
        ],
        "oldest first: 2 trailed the served 3 by one slot, 3 lost its own race"
    );
    assert_eq!(
        b(2) / 10_000,
        (K0 + 2) * 1000 / 30,
        "the stamp in ms on the line"
    );
    assert!(
        feed.push(b(4), pic(4)) == Pushed::Kept,
        "an on-time picture adds no event"
    );
    assert_eq!(feed.late_events().len(), 2);
}

/// The ring keeps the newest `NDI_LATE_EVENTS`, oldest first.
#[test]
fn the_late_events_keep_the_newest_ones() {
    let mut feed = FeedCore::default();
    feed.take(b(100));
    let extra = 8;
    for k in 0..(NDI_LATE_EVENTS as i64 + extra) {
        assert_eq!(feed.push(b(k), pic(1)), Pushed::Late, "{k}");
    }
    let events = feed.late_events();
    assert_eq!(events.len(), NDI_LATE_EVENTS);
    assert_eq!(events[0].behind_slots, 100 - extra, "the first 8 went");
    assert_eq!(
        events[NDI_LATE_EVENTS - 1].behind_slots,
        100 - (NDI_LATE_EVENTS as i64 + extra - 1)
    );
    let status = {
        let shared = NdiFeed::default();
        shared.take_at(b(5), 1_000);
        shared.push_at(b(4), pic(4), 1_120);
        shared.status()
    };
    assert_eq!(
        status.readback_late_events,
        vec![LateEvent {
            utc_ms: b(4) / 10_000,
            behind_slots: 1,
            late_us: 120
        }],
        "the status serves them"
    );
}

/// #279 gate 2: a late picture carries how long after the take that served
/// the boundary before it it came, on the instants the threads pass.
#[test]
fn a_late_picture_says_how_long_after_its_take_it_came() {
    let mut feed = FeedCore::default();
    assert!(feed.take_at(b(7), 5_000).is_none());
    assert_eq!(feed.push_at(b(7), pic(7), 5_380), Pushed::Late);
    assert!(feed.take_at(b(8), 38_333).is_none());
    assert_eq!(feed.push_at(b(6), pic(6), 41_000), Pushed::Late);
    assert_eq!(
        feed.late_events(),
        vec![
            LateEvent {
                utc_ms: b(7) / 10_000,
                behind_slots: 0,
                late_us: 380
            },
            LateEvent {
                utc_ms: b(6) / 10_000,
                behind_slots: 2,
                late_us: 2_667
            },
        ],
        "each from the take before it: 7 lost its own race by 380 us, 6 came 2.667 ms after 8's take"
    );
    assert_eq!(
        feed.push_at(b(9), pic(9), 41_100),
        Pushed::Kept,
        "an on-time picture adds no event"
    );
    assert_eq!(feed.late_events().len(), 2);
}
