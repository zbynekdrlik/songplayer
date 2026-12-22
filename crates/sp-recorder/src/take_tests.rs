use super::*;

/// 22.12.2026 18:00:00 UTC: a whole second, so its slot is a multiple of 30.
const T: i64 = 17_979_624_000_000_000;

/// The stamp `n` slots after `T`.
fn at(n: i64) -> i64 {
    grid_boundary_100ns(grid_index_100ns(T, 30) + n, 30)
}

fn picture(take: &mut Take, n: i64, value: u8) {
    take.picture(at(n), at(n) + 100_000, vec![value]).unwrap();
}

/// A stereo block of `samples`, left `value`, right `-value`.
fn sound(take: &mut Take, n: i64, value: f32, samples: usize) {
    let (left, right) = (vec![value; samples], vec![-value; samples]);
    take.sound(at(n), at(n) + 200_000, 48_000, &[&left, &right])
        .unwrap();
}

/// A one-second take: its axis is slots 30..60 when both sides start at 0.
/// Every slot's content is its number. `skip` slots get neither side's frame.
fn feed(take: &mut Take, slots: std::ops::Range<i64>) {
    for n in slots {
        sound(take, n, n as f32, 1600);
        picture(take, n, n as u8);
    }
}

fn kinds(p: &Placed) -> Vec<(Side, FaultKind, i64)> {
    p.faults
        .iter()
        .map(|f| (f.side, f.kind, (f.t_s * 30.0).round() as i64))
        .collect()
}

#[test]
fn both_sides_stand_where_their_stamps_say() {
    let mut take = Take::new(1);
    feed(&mut take, 0..61);
    let p = take.place().unwrap();
    assert_eq!(p.start_100ns, at(30));
    assert_eq!(p.channels, 2);
    let pictures: Vec<u8> = p.pictures.iter().map(|x| x.as_ref().unwrap()[0]).collect();
    assert_eq!(pictures, (30..60).collect::<Vec<u8>>());
    assert_eq!(p.sound.len(), 30 * 1600 * 2);
    for n in 0..30 {
        let slot = &p.sound[n * 3200..(n + 1) * 3200];
        let want = (n + 30) as f32;
        assert!(slot.chunks(2).all(|s| s == [want, -want]), "slot {n}");
    }
    assert_eq!(p.faults, []);
    assert_eq!((p.picture_report.frames, p.sound_report.frames), (30, 30));
    let arrival = p.picture_report.arrival.unwrap();
    assert_eq!((arrival.min_ms, arrival.max_ms), (10.0, 10.0));
}

#[test]
fn the_order_of_arrival_between_the_sides_moves_nothing() {
    // All the sound comes 12 slots after its picture, as from a long buffer.
    let mut late = Take::new(1);
    for n in 0..80 {
        picture(&mut late, n, n as u8);
        if n >= 12 {
            sound(&mut late, n - 12, (n - 12) as f32, 1600);
        }
    }
    let mut together = Take::new(1);
    feed(&mut together, 0..70);
    let (late, together) = (late.place().unwrap(), together.place().unwrap());
    assert_eq!(late.pictures, together.pictures);
    assert!(late.sound == together.sound);
    assert_eq!(late.faults, []);
}

#[test]
fn the_axis_starts_a_second_after_the_later_side() {
    let mut take = Take::new(1);
    for n in 0..70 {
        picture(&mut take, n, n as u8);
    }
    for n in 5..70 {
        sound(&mut take, n, 1.0, 1600);
    }
    assert_eq!(take.place().unwrap().start_100ns, at(35));
}

#[test]
fn missing_frames_leave_holes_and_are_counted() {
    let mut take = Take::new(1);
    for n in 0..61 {
        if n != 40 && n != 41 {
            picture(&mut take, n, 1);
        }
        if n != 45 {
            sound(&mut take, n, 1.0, 1600);
        }
    }
    let p = take.place().unwrap();
    use FaultKind::Missing;
    assert_eq!(
        kinds(&p),
        [
            (Side::Picture, Missing, 10),
            (Side::Picture, Missing, 11),
            (Side::Sound, Missing, 15)
        ]
    );
    assert_eq!((p.picture_report.missing, p.sound_report.missing), (2, 1));
    assert!(p.pictures[10].is_none() && p.pictures[12].is_some());
    // The hole is silence, and what follows it stays at its own time.
    assert!(p.sound[15 * 3200..16 * 3200].iter().all(|&s| s == 0.0));
    assert_eq!(p.sound[16 * 3200], 1.0);
}

#[test]
fn a_doubled_stamp_is_counted_and_the_first_content_stays() {
    let mut take = Take::new(1);
    feed(&mut take, 0..41);
    picture(&mut take, 40, 200);
    sound(&mut take, 40, 9.0, 1600);
    feed(&mut take, 41..61);
    let p = take.place().unwrap();
    assert_eq!(
        kinds(&p),
        [
            (Side::Picture, FaultKind::Doubled, 10),
            (Side::Sound, FaultKind::Doubled, 10)
        ]
    );
    assert_eq!((p.picture_report.doubled, p.sound_report.doubled), (1, 1));
    assert_eq!(p.pictures[10], Some(vec![40]));
    assert_eq!((p.sound[11 * 3200 - 2], p.sound[11 * 3200]), (40.0, 41.0));
}

#[test]
fn blocks_of_one_stamp_follow_each_other() {
    let mut take = Take::new(1);
    for n in 0..61 {
        picture(&mut take, n, 1);
        sound(&mut take, n, 1.0, 1000);
        sound(&mut take, n, 2.0, 600);
    }
    let p = take.place().unwrap();
    assert_eq!(p.faults, []);
    assert_eq!(
        (p.sound[1998], p.sound[2000], p.sound[3198]),
        (1.0, 2.0, 2.0)
    );
    assert_eq!(p.sound_report.frames, 60);
}

#[test]
fn too_few_samples_are_short_and_padded() {
    let mut take = Take::new(1);
    for n in 0..61 {
        picture(&mut take, n, 1);
        sound(&mut take, n, 1.0, if n == 33 { 1599 } else { 1600 });
    }
    let p = take.place().unwrap();
    assert_eq!(kinds(&p), [(Side::Sound, FaultKind::Short, 3)]);
    assert_eq!(p.sound_report.short, 1);
    assert_eq!((p.sound[4 * 3200 - 2], p.sound[4 * 3200]), (0.0, 1.0));
}

#[test]
fn a_stamp_that_goes_back_is_out_of_order() {
    let mut take = Take::new(1);
    for n in 0..61 {
        // 50 and 51 swap.
        let n = match n {
            50 => 51,
            51 => 50,
            n => n,
        };
        picture(&mut take, n, n as u8);
        sound(&mut take, n, 1.0, 1600);
    }
    let p = take.place().unwrap();
    assert_eq!(
        kinds(&p),
        [
            (Side::Picture, FaultKind::OutOfOrder, 20),
            (Side::Sound, FaultKind::OutOfOrder, 20)
        ]
    );
    assert_eq!(p.picture_report.out_of_order, 1);
    assert_eq!(p.pictures[20], Some(vec![50]), "still placed by its stamp");
}

#[test]
fn a_stamp_off_the_grid_is_a_fault() {
    let mut take = Take::new(1);
    feed(&mut take, 0..35);
    take.picture(at(35) + 1, 0, vec![1]).unwrap();
    sound(&mut take, 35, 1.0, 1600);
    feed(&mut take, 36..61);
    let p = take.place().unwrap();
    assert_eq!(kinds(&p), [(Side::Picture, FaultKind::OffGrid, 5)]);
    assert_eq!(p.picture_report.off_grid, 1);
}

#[test]
fn a_frame_without_a_fleet_stamp_is_refused() {
    let mut take = Take::new(1);
    for stamp in [0, i64::MAX, 15_778_368_000_000_000 - 1] {
        let err = take.picture(stamp, 0, vec![]).unwrap_err();
        assert_eq!(err, format!("picture: the stamp {stamp} is no fleet time"));
    }
    let err = take.sound(0, 0, 48_000, &[&[0.0]]).unwrap_err();
    assert_eq!(err, "sound: the stamp 0 is no fleet time");
}

#[test]
fn an_unknown_sound_format_is_refused() {
    let mut take = Take::new(1);
    let block = [0.0f32; 4];
    assert_eq!(
        take.sound(T, T, 44_100, &[&block]).unwrap_err(),
        "sound: 44100 Hz, not 48000"
    );
    assert_eq!(
        take.sound(T, T, 48_000, &[]).unwrap_err(),
        "sound: a block with no channel"
    );
    take.sound(T, T, 48_000, &[&block, &block]).unwrap();
    assert_eq!(
        take.sound(T, T, 48_000, &[&block]).unwrap_err(),
        "sound: 1 channels after 2"
    );
}

#[test]
fn a_side_that_never_came_is_named() {
    let mut take = Take::new(1);
    assert_eq!(take.seen(), (false, false));
    sound(&mut take, 0, 1.0, 1600);
    assert_eq!(take.seen(), (false, true));
    assert_eq!(take.place().unwrap_err(), "no picture came");
    let mut take = Take::new(1);
    picture(&mut take, 0, 1);
    assert_eq!(take.seen(), (true, false));
    assert_eq!(take.place().unwrap_err(), "no sound came");
}

#[test]
fn a_take_is_complete_once_both_sides_passed_its_end() {
    let mut take = Take::new(1);
    assert!(!take.complete());
    feed(&mut take, 0..60);
    assert!(!take.complete());
    picture(&mut take, 60, 1);
    assert!(!take.complete(), "the sound has not");
    sound(&mut take, 60, 1.0, 1600);
    assert!(take.complete());

    let mut take = Take::new(1);
    feed(&mut take, 0..60);
    sound(&mut take, 60, 1.0, 1600);
    assert!(!take.complete(), "the picture has not");
}

#[test]
fn a_slot_time_counts_from_the_axis_start() {
    // 100 ns units: a slot of 333 333 or 333 334.
    let first = grid_index_100ns(T, 30) + 1;
    assert_eq!(slot_time_100ns(first, 0), 0);
    assert_eq!(slot_time_100ns(first, 1), 333_333);
    assert_eq!(slot_time_100ns(first, 2), 666_667);
    assert_eq!(slot_time_100ns(first, 30), 10_000_000);
}

/// Slot `n`'s pair stamped `n + shift`, 10 ms after its true time.
fn pair(take: &mut Take, n: i64, shift: i64) {
    let arrived = at(n) + 100_000;
    take.picture(at(n + shift), arrived, vec![n as u8]).unwrap();
    let plane = vec![n as f32; 1600];
    take.sound(at(n + shift), arrived, 48_000, &[&plane, &plane])
        .unwrap();
}

#[test]
fn a_clock_step_is_named_and_explains_its_own_faults() {
    // A forward step brings the axis' end that much earlier.
    for (shift, ms, until) in [(4, 133.3, 57), (-3, -100.0, 70)] {
        let mut take = Take::new(1);
        for n in 0..45 {
            pair(&mut take, n, 0);
        }
        for n in 45..until {
            pair(&mut take, n, shift);
        }
        let p = take.place().unwrap();
        assert!(!p.faults.is_empty(), "never silent");
        assert_eq!(p.clock_steps, [ClockStep { t_s: 0.5, ms }]);
        assert_eq!(p.left, Left::default());
    }
}

#[test]
fn a_fault_beside_a_clock_step_is_left() {
    let mut take = Take::new(1);
    for n in (0..60).filter(|n| *n != 38) {
        pair(&mut take, n, if n < 45 { 0 } else { 4 });
    }
    sound(&mut take, 54, 1.0, 1600);
    let p = take.place().unwrap();
    assert_eq!(p.clock_steps.len(), 1);
    let left = Left {
        picture_missing: 1,
        sound_missing: 1,
        // Slot 54 came again: doubled, and older than the newest.
        other: 2,
    };
    assert_eq!(p.left, left);
}

#[test]
fn without_a_clock_step_every_fault_is_left() {
    // The same three boundaries missing in both sides.
    let mut take = Take::new(1);
    for n in (0..61).filter(|n| !(40..43).contains(n)) {
        pair(&mut take, n, 0);
    }
    let p = take.place().unwrap();
    assert_eq!(p.clock_steps, []);
    let left = Left {
        picture_missing: 3,
        sound_missing: 3,
        other: 0,
    };
    assert_eq!(p.left, left);
}
