//! #289 step 4: a VBAN output's schedule, how stamps follow each other, and a
//! hole on the wire: faded, counted, filled with silence where there is time.

use std::io;
use std::net::SocketAddr;

use super::*;
use crate::playback::audio_out_block::ProgramBlock;
use crate::playback::vban_out::tests::{FakeClock, L, RecordingSink, active_config};
use crate::playback::vban_out::{VbanClock, VbanOut, VbanSender, VbanSink};
use crate::playback::vban_packet::tests::parse_packet;
use crate::playback::vban_packet::{VBAN_BLOCK_SAMPLES, VbanFormat};
use sp_core::audio_outputs::VbanSampleFormat;

const D: i64 = 17_900_000_000_000_000;
const SLOT: i64 = SLOT_100NS;
const S: i64 = 10_000_000;

#[test]
fn the_first_packet_leaves_the_converter_and_the_hold_earlier() {
    let t = Timing::of(66.6666, 48_000);
    assert_eq!(
        t,
        Timing {
            delay_100ns: 666_666,
            least_100ns: 150_000,
            first_100ns: 616_666,
            max_wait_100ns: 666_666 + 6 * SLOT,
        }
    );
    // 260 frames at 96 kHz are 2.7083 ms.
    let t = Timing::of(83.333, 96_000);
    assert_eq!((t.least_100ns, t.first_100ns), (177_083, 756_247));
    // Too short: the least one.
    let t = Timing::of(3.0, 48_000);
    assert_eq!((t.delay_100ns, t.first_100ns), (150_000, 100_000));
}

#[test]
fn a_stamp_a_slot_on_follows_and_anything_else_is_named() {
    let mut s = Stamps::default();
    let mut see = |due| s.see(due, D, 0, 0);
    assert_eq!(see(D), Follow::First);
    assert_eq!(see(D + SLOT), Follow::Next);
    // The grid's rounding, and just under half a slot off.
    assert_eq!(see(D + 2 * SLOT + 1), Follow::Next);
    let at = D + 2 * SLOT + 1;
    assert_eq!(see(at + SLOT + SLOT / 2 - 1), Follow::Next);
    let at = at + SLOT + SLOT / 2 - 1;
    // Two slots on: one is missing; five on: four are.
    assert_eq!(see(at + 2 * SLOT), Follow::Gap(1));
    let at = at + 2 * SLOT;
    assert_eq!(see(at + 5 * SLOT), Follow::Gap(4));
    let at = at + 5 * SLOT;
    // Back, and the same again.
    assert_eq!(see(at - 3 * SLOT), Follow::Jump);
    assert_eq!(see(at - 3 * SLOT), Follow::Jump);
}

#[test]
fn a_date_step_of_vbans_own_clock_is_no_hole() {
    assert_eq!(
        FakeClock::at(D).moved_100ns(),
        0,
        "a clock that never moves"
    );
    let r = 300_000;
    let mut s = Stamps::default();
    assert_eq!(s.see(D, D, 7, 0), Follow::First);
    // The clock moved by r, the stamps jump by it a little later: no hole.
    assert_eq!(s.see(D + SLOT, D + SLOT, 7 + r, 0), Follow::Next);
    let at = D + 2 * SLOT + r;
    assert_eq!(s.see(at, D + 2 * SLOT, 7 + r, 0), Follow::Next);
    // Used up: the same jump again is a hole.
    let at = at + SLOT + r;
    assert_eq!(s.see(at, D + 3 * SLOT, 7 + r, 0), Follow::Gap(1));
    // A step and a missing boundary at once: one is missing.
    let at = at + 2 * SLOT + r;
    assert_eq!(s.see(at, D + 5 * SLOT, 7 + 2 * r, 0), Follow::Gap(1));
}

/// The grid's rounding, a few units, neither uses a movement up nor keeps it
/// from explaining its jump; exactly half a slot off is no boundary.
#[test]
fn a_rounded_stamp_keeps_the_date_step_for_its_jump() {
    let r = 300_000;
    let mut s = Stamps::default();
    s.see(D, D, 0, 0);
    assert_eq!(s.see(D + SLOT + 3, D, r, 0), Follow::Next);
    let at = D + 2 * SLOT + 3 + r + 5;
    assert_eq!(s.see(at, D, r, 0), Follow::Next, "the step, 5 units off");
    assert_eq!(s.see(at + SLOT + SLOT / 2, D, r, 0), Follow::Jump);
    let at = at + SLOT + SLOT / 2;
    assert_eq!(s.see(at + SLOT / 2 + 1, D, r, 0), Follow::Jump);
}

#[test]
fn a_date_step_explains_a_jump_for_a_second_over_the_delay() {
    let r = 300_000;
    for (after, want) in [(3 * S, Follow::Next), (3 * S + 1, Follow::Gap(1))] {
        let mut s = Stamps::default();
        s.see(D, D, 0, 2 * S);
        s.see(D + SLOT, D, r, 2 * S);
        let due = D + 2 * SLOT + r;
        assert_eq!(s.see(due, D + after, r, 2 * S), want, "{after}");
    }
}

#[test]
fn only_boundaries_still_due_are_filled_oldest_first() {
    let t = Timing::of(66.6666, 48_000);
    let of = |missing, now| {
        fills(t, D, missing, now)
            .map(|due| D - due)
            .collect::<Vec<_>>()
    };
    // Handed a slot ahead: one missing boundary is due in 28 ms, two too.
    assert_eq!(of(1, D - SLOT), [SLOT]);
    assert_eq!(of(2, D - SLOT), [2 * SLOT, SLOT]);
    // Four: those whose first packet is over 2 ms past are left out.
    assert_eq!(of(4, D - SLOT), [2 * SLOT, SLOT]);
    let edge = D - SLOT + t.first_100ns + VBAN_LATE_100NS;
    assert_eq!(of(1, edge), [SLOT]);
    assert!(of(1, edge + 1).is_empty());
    // A clock far behind the stamps: bounded by what the output may hold.
    assert_eq!(of(1_000_000, 0).len(), 8);
}

fn block(due: i64, v: f32) -> ProgramBlock {
    ProgramBlock {
        due_100ns: due,
        samples: Some(vec![v; VBAN_BLOCK_SAMPLES].into()),
        substituted: false,
    }
}

/// The blocks of boundaries `ks`, each handed over a slot ahead, through one
/// output: its left channel in the order sent, and its send instants.
fn sent(out: &VbanOut, ks: &[i64]) -> (Vec<f32>, Vec<i64>) {
    out.set_config(active_config(&["10.0.0.1:6980"]));
    let mut clock = FakeClock::at(D - SLOT);
    let mut sink = RecordingSink::on(&clock);
    let mut sender = VbanSender::for_out(out);
    for &k in ks {
        let handed = D + (k - 1) * SLOT;
        let now = clock.now_100ns();
        clock.sleep_100ns((handed - now).max(0));
        let before = sink.sent.len();
        let n = sender.send_block(out, &block(D + k * SLOT, 0.5), &mut sink, &mut clock);
        assert_eq!(n, sink.sent.len() - before, "the silence is counted too");
    }
    (left_of(&sink), sink.sent.iter().map(|s| s.0).collect())
}

fn steepest(x: &[f32]) -> f32 {
    x.windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .fold(0.0, f32::max)
}

/// One boundary missing: counted once, faded out and in, silent in its own
/// place, every packet on time: the receiver never runs short.
#[test]
fn a_missing_boundary_is_one_faded_silence_with_every_packet_on_time() {
    for rate in [48_000u32, 96_000] {
        let format = VbanFormat::new(rate, VbanSampleFormat::Int24).unwrap();
        let out = VbanOut::for_destination(format, 83.333);
        let (left, at) = sent(&out, &[0, 1, 2, 3, 5, 6, 7]);
        let per_block = format.packets_per_block();
        assert_eq!(at.len(), 8 * per_block, "{rate}: the hole is sent too");
        let first = D + out.timing().first_100ns;
        for (k, at) in at.iter().step_by(per_block).enumerate() {
            assert_eq!(*at, first + k as i64 * SLOT, "{rate}: boundary {k}");
        }
        let st = out.status();
        assert_eq!((st.gaps, st.late_sends), (1, 0), "{rate}");
        // A 5 ms fade is 1/240 of full scale a frame at 48 kHz.
        assert!(steepest(&left) < 0.004, "{rate}: {}", steepest(&left));
        let block = rate as usize / 30;
        let hole = &left[4 * block + block / 2..5 * block];
        assert!(hole.iter().all(|x| x.abs() < 1e-4), "{rate}: silent");
        assert!((left[left.len() - 1] - 0.5).abs() < 1e-3, "{rate}: back");
    }
}

/// A hole longer than what is still due: the rest is sent in time, nothing
/// late, and the join is faded all the same.
#[test]
fn a_long_hole_is_faded_and_only_the_part_still_due_is_filled() {
    let out = VbanOut::for_destination(VbanFormat::PROGRAM, 66.6666);
    let (left, at) = sent(&out, &[0, 1, 2, 12, 13]);
    // Boundaries 10 and 11 were still due when 12 came.
    assert_eq!(at.len(), 7 * 8);
    assert_eq!(at[3 * 8], D + 10 * SLOT + L);
    let st = out.status();
    assert_eq!((st.gaps, st.late_sends), (1, 0));
    assert!(steepest(&left) < 0.004, "{}", steepest(&left));
}

/// The program going back is faded and is no hole; blocks that follow each
/// other are never touched.
#[test]
fn a_jump_back_is_faded_and_not_counted() {
    let out = VbanOut::for_destination(VbanFormat::PROGRAM, 66.6666);
    let (left, _) = sent(&out, &[0, 1, 2, 3]);
    assert!(left[600..].iter().all(|&x| (x - 0.5).abs() < 1e-6));
    let (left, at) = sent(&out, &[4, 5, 3, 4]);
    assert_eq!(at.len(), 4 * 8);
    assert_eq!(out.status().gaps, 0);
    assert!(left[600..].contains(&0.0), "faded out");
    assert!(steepest(&left) < 0.004);
}

/// An output switched off and on again starts afresh: the held end of the old
/// audio is not heard, no hole is counted.
#[test]
fn an_output_off_and_on_again_starts_from_silence() {
    let out = VbanOut::for_destination(VbanFormat::PROGRAM, 66.6666);
    let on = active_config(&["10.0.0.1:6980"]);
    out.set_config(on.clone());
    let mut clock = FakeClock::at(D);
    let mut sink = RecordingSink::on(&clock);
    let mut sender = VbanSender::for_out(&out);
    sender.send_block(&out, &block(D, 0.5), &mut sink, &mut clock);
    out.set_config(super::super::VbanConfig::default());
    sender.send_block(&out, &block(D + SLOT, 0.5), &mut sink, &mut clock);
    out.set_config(on);
    sink.sent.clear();
    sender.send_block(&out, &block(D + 9 * SLOT, 0.5), &mut sink, &mut clock);
    assert_eq!(out.status().gaps, 0);
    let first = parse_packet(&sink.sent[0].2).samples;
    assert!(first.iter().all(|&x| x == 0), "nothing of the old block");
}

/// Block `k` of a 100 Hz sine at half scale (60 degrees a block's end: every
/// boundary not a multiple of three lies far from zero).
fn sine(k: i64) -> std::sync::Arc<[f32]> {
    (0..1_600)
        .flat_map(|i| {
            let t = (k * 1_600 + i) as f64 / 48_000.0;
            [((t * 100.0 * std::f64::consts::TAU).sin() * 0.5) as f32; 2]
        })
        .collect()
}

/// #289 review M3: the program's standby silence, and a block that was none,
/// come with the next stamp: no hole, and still a step of the sound.
#[test]
fn sound_and_silence_on_consecutive_stamps_meet_under_fades() {
    for rate in [48_000u32, 96_000] {
        let format = VbanFormat::new(rate, VbanSampleFormat::Int24).unwrap();
        for (what, silent) in [
            ("standby", ProgramBlock::silence(0)),
            ("substituted", ProgramBlock::copied(0, &[])),
        ] {
            let out = VbanOut::for_destination(format, 83.333);
            out.set_config(active_config(&["10.0.0.1:6980"]));
            let mut clock = FakeClock::at(D - SLOT);
            let mut sink = RecordingSink::on(&clock);
            let mut sender = VbanSender::for_out(&out);
            for k in 0..12 {
                let samples = (!(4..7).contains(&k)).then(|| sine(k));
                let block = ProgramBlock {
                    due_100ns: D + k * SLOT,
                    substituted: samples.is_none() && silent.substituted,
                    samples,
                };
                sender.send_block(&out, &block, &mut sink, &mut clock);
            }
            let left = left_of(&sink);
            let frames = rate as usize / 30;
            // The hold is 5 ms: each change shows up to a block later.
            let into = steepest(&left[4 * frames - 100..6 * frames]);
            let back = steepest(&left[7 * frames - 100..9 * frames]);
            println!("MEASURE vban {rate} {what}: into silence {into}, back {back}");
            // The sine's own slope and a 5 ms fade of it.
            let most = 0.5 * (0.0132 + 0.0042) * 48_000.0 / rate as f32;
            assert!(into < most, "{rate} {what}: into silence {into}");
            assert!(back < most, "{rate} {what}: back {back}");
            let quiet = &left[5 * frames + frames / 2..7 * frames];
            assert!(quiet.iter().all(|x| x.abs() < 1e-4), "{rate} {what}");
            assert_eq!(out.status().gaps, 0, "no hole");
        }
    }
}

/// Silence that goes on is no change: nothing is faded twice, and sound that
/// goes on is never touched.
#[test]
fn only_the_change_itself_is_faded() {
    let out = VbanOut::for_destination(VbanFormat::PROGRAM, 66.6666);
    let (left, _) = sent(&out, &[0, 1, 2, 3, 4, 5]);
    assert!(left[600..].iter().all(|&x| (x - 0.5).abs() < 1e-6));
}

fn left_of(sink: &RecordingSink) -> Vec<f32> {
    sink.sent
        .iter()
        .flat_map(|(_, _, p)| parse_packet(p).samples.into_iter().step_by(2))
        .map(|x| x as f32 / 8_388_607.0)
        .collect()
}

/// #289 review M4: an output that stops (its entry changed, went off or was
/// removed) ends in silence: one tail, only as long as the fade, on schedule.
#[test]
fn a_stopped_output_ends_with_one_faded_tail() {
    use crate::playback::vban_out::run_vban_loop;
    for (rate, packets) in [(44_100u32, 2), (48_000, 2), (96_000, 3), (192_000, 5)] {
        let format = VbanFormat::new(rate, VbanSampleFormat::Int24).unwrap();
        let out = VbanOut::for_destination(format, 83.333);
        out.set_config(active_config(&["10.0.0.1:6980"]));
        for k in 0..3 {
            out.push(block(D + k * SLOT, 0.5));
        }
        out.stop();
        let mut clock = FakeClock::at(D - SLOT);
        let mut sink = RecordingSink::on(&clock);
        run_vban_loop(&out, &mut sink, &mut clock);
        let left = left_of(&sink);
        let last = left[left.len() - 1].abs();
        println!("MEASURE vban {rate} stop: the last sample {last}");
        assert!(last < 1e-6, "{rate}: it ends at {last}");
        assert!(steepest(&left) < 0.0045, "{rate}: {}", steepest(&left));
        let per_block = format.packets_per_block();
        assert_eq!(sink.sent.len(), 3 * per_block + packets, "{rate}");
        let hold = rate as usize / 200;
        assert!(packets * format.packet_frames() >= hold, "{rate}: the fade");
        let first = D + out.timing().first_100ns;
        assert_eq!(sink.sent[3 * per_block].0, first + 3 * SLOT, "{rate}");
        assert_eq!(out.status().late_sends, 0, "{rate}");
    }
}

#[test]
fn an_output_that_sent_nothing_has_no_tail() {
    use crate::playback::vban_out::run_vban_loop;
    let out = VbanOut::for_destination(VbanFormat::PROGRAM, 66.6666);
    out.set_config(active_config(&["10.0.0.1:6980"]));
    out.stop();
    let mut clock = FakeClock::at(D);
    let mut sink = RecordingSink::on(&clock);
    run_vban_loop(&out, &mut sink, &mut clock);
    assert!(sink.sent.is_empty());
}

/// A tail whose time has passed (the thread woke late) is not sent: the
/// receiver ran dry already, it would only play a scrap of sound later.
#[test]
fn a_tail_past_due_is_not_sent() {
    let out = VbanOut::for_destination(VbanFormat::PROGRAM, 66.6666);
    out.set_config(active_config(&["10.0.0.1:6980"]));
    let first = out.timing().first_100ns;
    // The tail belongs to the boundary after the one sent.
    let tail_at = D + SLOT + first;
    for (late, packets) in [(0, 2), (SLOT, 0), (S, 0)] {
        let mut clock = FakeClock::at(D);
        let mut sink = RecordingSink::on(&clock);
        let mut sender = VbanSender::for_out(&out);
        sender.send_block(&out, &block(D, 0.5), &mut sink, &mut clock);
        let block_packets = sink.sent.len();
        assert_eq!(block_packets, VbanFormat::PROGRAM.packets_per_block());
        clock
            .now
            .store(tail_at + late, std::sync::atomic::Ordering::SeqCst);
        sender.finish(&out, &mut sink, &mut clock);
        assert_eq!(sink.sent.len() - block_packets, packets, "{late}");
        assert_eq!(sender.next_counter() as usize, sink.sent.len(), "{late}");
    }
}

/// An output that sent sound and then lost its target has no tail.
#[test]
fn an_output_with_no_target_left_has_no_tail() {
    let out = VbanOut::for_destination(VbanFormat::PROGRAM, 66.6666);
    out.set_config(active_config(&["10.0.0.1:6980"]));
    let mut clock = FakeClock::at(D);
    let mut sink = RecordingSink::on(&clock);
    let mut sender = VbanSender::for_out(&out);
    sender.send_block(&out, &block(D, 0.5), &mut sink, &mut clock);
    let sent = sink.sent.len();
    assert!(sent > 0);
    out.set_config(active_config(&[]));
    assert!(!out.config().is_active());
    sender.finish(&out, &mut sink, &mut clock);
    assert_eq!(sink.sent.len(), sent);
}

/// Discards its output at the first packet, as the outputs task does while
/// the thread is sending.
struct Discarding<'a> {
    sink: RecordingSink,
    out: &'a VbanOut,
}

impl VbanSink for Discarding<'_> {
    fn send_packet(&mut self, packet: &[u8], addr: SocketAddr) -> io::Result<usize> {
        self.out.discard();
        self.sink.send_packet(packet, addr)
    }
}

/// Discarded with blocks still queued: the block the thread holds goes out
/// whole, its tail right behind it, the queued ones never.
#[test]
fn a_discarded_output_drops_its_queue_and_fades_out_behind_the_block_it_holds() {
    use crate::playback::vban_out::run_vban_loop;
    let out = VbanOut::for_destination(VbanFormat::PROGRAM, 66.6666);
    out.set_config(active_config(&["10.0.0.1:6980"]));
    for k in 0..3 {
        out.push(block(D + k * SLOT, 0.5));
    }
    let mut clock = FakeClock::at(D - SLOT);
    let mut sink = Discarding {
        sink: RecordingSink::on(&clock),
        out: &out,
    };
    run_vban_loop(&out, &mut sink, &mut clock);
    let per_block = VbanFormat::PROGRAM.packets_per_block();
    let sent = &sink.sink.sent;
    assert_eq!(sent.len(), per_block + 2, "one block and its tail");
    let first = D + out.timing().first_100ns;
    assert_eq!((sent[0].0, sent[per_block].0), (first, first + SLOT));
    let left = left_of(&sink.sink);
    assert!(left[left.len() - 1].abs() < 1e-6);
    assert!(steepest(&left) < 0.0045, "{}", steepest(&left));
}
