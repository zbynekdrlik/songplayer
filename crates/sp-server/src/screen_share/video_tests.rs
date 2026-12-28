use super::{
    ARRIVAL_WINDOW_US, AccessUnit, ArrivalClock, MAX_DECODED, MAX_QUEUED_AUS, Picture, VideoQueue,
};
use crate::playback::frame_buf::SharedFrame;

fn au(key: bool, ts_us: i64) -> AccessUnit {
    AccessUnit {
        key,
        ts_us,
        data: vec![u8::from(key)],
    }
}

fn pic(ts_us: i64) -> Picture {
    Picture {
        ts_us,
        width: 2,
        height: 2,
        nv12: SharedFrame::new(vec![0; 6]),
    }
}

#[test]
fn a_delta_before_the_first_key_unit_is_dropped() {
    let mut q = VideoQueue::new(1);
    q.push(au(false, 1));
    q.push(au(false, 2));
    assert_eq!(q.queued(), 0);
    assert_eq!(q.dropped(), 2);
    q.push(au(true, 3));
    q.push(au(false, 4));
    assert_eq!(q.queued(), 2);
    assert_eq!(q.received(), 4);
    assert_eq!(q.next_to_decode(), Some((1, au(true, 3))));
    assert_eq!(q.next_to_decode(), Some((1, au(false, 4))));
    assert_eq!(q.next_to_decode(), None);
}

#[test]
fn a_full_queue_drops_everything_and_waits_for_a_key_unit() {
    let mut q = VideoQueue::new(1);
    q.push(au(true, 0));
    for k in 1..MAX_QUEUED_AUS as i64 {
        q.push(au(false, k));
    }
    assert_eq!(q.queued(), MAX_QUEUED_AUS);
    assert_eq!(q.dropped(), 0);
    q.push(au(false, 1_000));
    assert_eq!(q.queued(), 0);
    assert_eq!(q.dropped(), MAX_QUEUED_AUS as u64 + 1);
    q.push(au(true, 1_001));
    assert_eq!(q.queued(), 1);
}

#[test]
fn a_full_queue_keeps_a_key_unit_that_overflows_it() {
    let mut q = VideoQueue::new(1);
    for k in 0..MAX_QUEUED_AUS as i64 {
        q.push(au(true, k));
    }
    q.push(au(true, 999));
    assert_eq!(q.queued(), 1);
    assert_eq!(q.next_to_decode(), Some((1, au(true, 999))));
}

#[test]
fn decoding_waits_while_enough_pictures_wait() {
    let mut q = VideoQueue::new(1);
    for k in 0..10 {
        q.push(au(k == 0, k));
    }
    for k in 0..MAX_DECODED as i64 {
        assert!(q.next_to_decode().is_some());
        q.push_picture(1, pic(k));
    }
    assert_eq!(q.decoded(), MAX_DECODED);
    assert_eq!(q.next_to_decode(), None);
    assert!(q.take_due(0).is_some());
    assert!(q.next_to_decode().is_some());
}

#[test]
fn a_boundary_takes_the_newest_due_picture_and_drops_the_older_ones() {
    let mut q = VideoQueue::new(1);
    for ts in [10, 20, 30, 40] {
        q.push_picture(1, pic(ts));
    }
    assert!(q.take_due(9).is_none());
    assert_eq!(q.take_due(10).map(|p| p.ts_us), Some(10));
    assert_eq!(q.take_due(35).map(|p| p.ts_us), Some(30));
    assert_eq!(q.decoded(), 1);
    assert!(q.take_due(39).is_none());
    assert_eq!(q.take_due(100).map(|p| p.ts_us), Some(40));
    assert_eq!(q.decoded(), 0);
}

#[test]
fn a_picture_debug_names_its_stamp_and_size() {
    let s = format!("{:?}", pic(7));
    assert!(s.contains("ts_us: 7") && s.contains("width: 2"), "{s}");
}

#[test]
fn the_arrival_clock_uses_the_least_delayed_unit() {
    let mut c = ArrivalClock::default();
    assert_eq!(c.offset_us(), None);
    assert_eq!(c.play_ts_us(1_000, 0), None);
    c.note(1_000_000, 900_000);
    c.note(1_100_000, 1_050_000);
    c.note(1_200_000, 1_080_000);
    assert_eq!(c.offset_us(), Some(50_000));
    assert_eq!(c.play_ts_us(2_000_000, 400_000), Some(1_550_000));
}

#[test]
fn the_arrival_clock_forgets_offsets_older_than_two_windows() {
    let mut c = ArrivalClock::default();
    c.note(0, -10);
    // The next window: the previous window's 10 still counts.
    c.note(ARRIVAL_WINDOW_US, ARRIVAL_WINDOW_US - 50);
    assert_eq!(c.offset_us(), Some(10));
    // One more window: only the last two (50, 70) count.
    c.note(2 * ARRIVAL_WINDOW_US, 2 * ARRIVAL_WINDOW_US - 70);
    assert_eq!(c.offset_us(), Some(50));
    // Just under a window later: still the same window.
    c.note(3 * ARRIVAL_WINDOW_US - 1, 3 * ARRIVAL_WINDOW_US - 1 - 60);
    assert_eq!(c.offset_us(), Some(50));
    c.note(3 * ARRIVAL_WINDOW_US, 3 * ARRIVAL_WINDOW_US - 80);
    assert_eq!(c.offset_us(), Some(60));
}

/// #360: the sound's stall gate reads the offset in use from `note` itself.
#[test]
fn noting_a_unit_gives_the_offset_in_use() {
    let mut c = ArrivalClock::default();
    assert_eq!(c.note(0, -30), 30);
    assert_eq!(c.note(1, -19), 20);
    // A later, more delayed unit: the least stays.
    assert_eq!(c.note(2, -48), 20);
    // The next window: the previous window's 20 still counts over its 40.
    assert_eq!(c.note(ARRIVAL_WINDOW_US, ARRIVAL_WINDOW_US - 40), 20);
    assert_eq!(c.note(ARRIVAL_WINDOW_US + 1, ARRIVAL_WINDOW_US - 9), 10);
    // One more: only the last two windows (10, 35).
    assert_eq!(
        c.note(2 * ARRIVAL_WINDOW_US, 2 * ARRIVAL_WINDOW_US - 35),
        10
    );
    assert_eq!(
        c.note(3 * ARRIVAL_WINDOW_US, 3 * ARRIVAL_WINDOW_US - 50),
        35
    );
    assert_eq!(c.offset_us(), Some(35));
}

#[test]
fn a_queue_over_its_bytes_drops_everything_and_waits_for_a_key_unit() {
    use super::MAX_QUEUED_BYTES;
    let big = |key, n| AccessUnit {
        key,
        ts_us: 0,
        data: vec![0; n],
    };
    assert_eq!(MAX_QUEUED_BYTES, 33_554_432);
    let mut q = VideoQueue::new(1);
    q.push(big(true, MAX_QUEUED_BYTES - 10));
    q.push(big(false, 10));
    assert_eq!((q.queued(), q.dropped()), (2, 0), "exactly full");
    q.push(big(false, 1));
    assert_eq!((q.queued(), q.dropped()), (0, 3));
    // Its bytes were given free, by the drop and by decoding.
    q.push(big(true, MAX_QUEUED_BYTES));
    assert!(q.next_to_decode().is_some());
    q.push(big(false, MAX_QUEUED_BYTES));
    assert_eq!((q.queued(), q.dropped()), (1, 3));
}

#[test]
fn a_picture_of_another_session_is_dropped() {
    let mut q = VideoQueue::new(2);
    assert!(!q.push_picture(1, pic(9_000_000)));
    assert!(q.push_picture(2, pic(5)));
    assert_eq!(q.take_due(10).map(|p| p.ts_us), Some(5));
}

#[test]
fn a_key_unit_is_needed_until_one_decodes() {
    let au = |key| AccessUnit {
        key,
        ts_us: 0,
        data: vec![1],
    };
    let mut q = VideoQueue::new(3);
    let state = |q: &VideoQueue| (q.needs_key(), q.keys_done());
    assert_eq!(state(&q), (true, 0));
    q.push(au(true));
    q.note_decoded(3, true, true);
    assert_eq!(state(&q), (false, 1));
    // A refused unit: the good ones after it change nothing, a key unit does.
    q.note_decoded(3, false, true);
    assert_eq!(state(&q), (false, 1));
    q.note_decoded(3, false, false);
    q.note_decoded(3, false, true);
    assert_eq!(state(&q), (true, 1));
    q.note_decoded(3, true, false);
    assert_eq!(state(&q), (true, 2), "refused itself");
    q.note_decoded(3, true, true);
    assert_eq!(state(&q), (false, 3));
    q.note_decoded(2, true, false);
    assert_eq!(state(&q), (false, 3), "a stale session's");
}

#[test]
fn key_units_dropped_by_a_full_queue_are_done_with() {
    let mut q = VideoQueue::new(1);
    let au = |key| AccessUnit {
        key,
        ts_us: 0,
        data: vec![1],
    };
    for k in 0..super::MAX_QUEUED_AUS {
        q.push(au(k % 100 == 0));
    }
    assert_eq!((q.needs_key(), q.keys_done()), (false, 0));
    q.push(au(false));
    assert_eq!((q.needs_key(), q.keys_done()), (true, 3));
    q.push(au(true));
    assert_eq!((q.needs_key(), q.keys_done()), (false, 3));
}

/// #360: a clock whose first unit arrives late in the program's time (the
/// window starts at 10 s, not 0): the window is counted from that unit, so
/// three units in its first 5 s give the least of them, and the next window
/// starts exactly 5 s after it.
#[test]
fn the_arrival_window_counts_from_the_first_unit() {
    let mut c = ArrivalClock::default();
    let t0 = 10_000_000;
    assert_eq!(c.note(t0, t0 - 30), 30);
    assert_eq!(c.note(t0 + 1_000, t0 + 1_000 - 50), 30);
    assert_eq!(
        c.note(t0 + ARRIVAL_WINDOW_US - 1, t0 + ARRIVAL_WINDOW_US - 61),
        30
    );
    // The next window: its 70 under the previous window's 30.
    let t1 = t0 + ARRIVAL_WINDOW_US;
    assert_eq!(c.note(t1, t1 - 70), 30);
    // One more window: the previous one's 70 only.
    let t2 = t1 + ARRIVAL_WINDOW_US;
    assert_eq!(c.note(t2, t2 - 90), 70);
}

/// Pictures shown of a share of 30 a second over 20 s of boundaries, its
/// pictures due `phase_us` before a boundary, their stamps ±3 ms off.
fn shown_at_phase(phase_us: i64) -> usize {
    let mut q = VideoQueue::new(1);
    let at = |k: i64| k * 100_000 / 3 + [0, 3_000, -3_000, 1_000, -2_000][k as usize % 5];
    q.push_picture(1, pic(at(0)));
    q.push_picture(1, pic(at(1)));
    let mut shown = 0;
    for k in 0..600 {
        q.push_picture(1, pic(at(k + 2)));
        shown += usize::from(q.take_due(k * 100_000 / 3 + phase_us).is_some());
    }
    shown
}

/// #364 (resolume-snv, 28.12.2026: 1366 of 1802 pictures shown): the phase
/// between a share and the grid is chance; no phase may drop pictures.
#[test]
fn a_share_at_the_grids_rate_shows_every_picture_at_any_phase() {
    for ms in 0..34 {
        let shown = shown_at_phase(ms * 1_000);
        assert!(shown >= 597, "{ms} ms: {shown} of 600 shown");
    }
}

/// The picture that waited goes out at the next boundary, also when the
/// share stands still after it.
#[test]
fn a_picture_just_due_waits_one_boundary_for_the_one_before_it() {
    let mut q = VideoQueue::new(1);
    q.push_picture(1, pic(0));
    q.push_picture(1, pic(33_333));
    assert_eq!(q.take_due(33_400).map(|p| p.ts_us), Some(0));
    assert_eq!(q.take_due(66_733).map(|p| p.ts_us), Some(33_333));
    assert!(q.take_due(100_066).is_none());
}

/// Behind by more than half a boundary, or a stream of over 50 pictures a
/// second: the newest, as before.
#[test]
fn a_share_that_is_behind_catches_up_with_its_newest_picture() {
    let mut q = VideoQueue::new(1);
    q.push_picture(1, pic(0));
    q.push_picture(1, pic(33_333));
    assert_eq!(q.take_due(50_000).map(|p| p.ts_us), Some(33_333));
    q.push_picture(1, pic(66_666));
    q.push_picture(1, pic(86_665));
    assert_eq!(q.take_due(86_700).map(|p| p.ts_us), Some(86_665));
}
