//! #381: the pictures keep their cadence after a seek, a resume, a start at a
//! point, a song change and a lag re-anchor, and in a play from 0:00.
//!
//! The real decoder, producer, pacer and emit-loop order of
//! `pacer_tests_song_end.rs` over files of every common rate. A file's picture
//! `k` has its exact time `k·den/num` rounded to a whole ms: DOWN as the
//! Windows reader does with an exact container, or to the NEAREST as a WebM
//! (VP9) stream carries it into its MP4.
//!
//! The sweeps take the positions a play can tell apart, not every ms
//! ([`edges`]): run over every ms of them, on the code before #381 and after
//! it, every other seek and start played as one of these. A resume takes one
//! picture for each rounding of their times, up to 12 spread over them
//! ([`pauses`]), and an item every third ms of one slot and its edges.

use std::collections::BTreeSet;

use sp_core::presentation_trim::{Part, Trim};
use sp_decoder::{DecodedVideoFrame, DecoderError, MediaStream, PixelFormat, VideoStream};
use sp_ndi::AudioFrame;

use super::{Cmd, End, Producer, Rec, anchored, b, dec, emit_loop, emit_on, enc, underruns};
use crate::playback::paced_producer::{DecodeProducer, start_song};
use crate::playback::pacer::{FrameBlend, PacedFrame, PacedSink};

const SONG: Part = Part {
    trim: Trim {
        start_ms: None,
        end_ms: None,
    },
    fade_ms: 0,
    still: false,
    item: None,
    xfade_ms: 0,
    hold_end: false,
    place: sp_core::fit::Place::Target,
};

const ITEM: Part = Part {
    trim: Trim {
        start_ms: None,
        end_ms: Some(90_000),
    },
    fade_ms: 0,
    still: false,
    item: None,
    xfade_ms: 0,
    hold_end: false,
    place: sp_core::fit::Place::Target,
};

/// How a file's picture times are rounded to ms.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Ms {
    Down,
    Nearest,
}

/// A rate `(num, den)` and its rounding.
#[derive(Clone, Copy, Debug)]
struct File(u64, u64, Ms);

const RATES: [(u64, u64); 11] = [
    (15, 1),
    (24_000, 1001),
    (24, 1),
    (25, 1),
    (30_000, 1001),
    (30, 1),
    (50, 1),
    (60_000, 1001),
    (60, 1),
    (120_000, 1001),
    (120, 1),
];

impl File {
    fn ms(self, k: u64) -> u64 {
        let File(num, den, ms) = self;
        match ms {
            Ms::Down => k * 1000 * den / num,
            Ms::Nearest => (k * 1000 * den + num / 2) / num,
        }
    }

    /// The exact time of picture `k`, in ms.
    fn exact_ms(self, k: u32) -> f64 {
        f64::from(k) * (1000 * self.1) as f64 / self.0 as f64
    }

    /// Slower than the grid and faster than half of it: its pictures are
    /// blended (#251).
    fn is_blended(self) -> bool {
        self.0 > 15 * self.1 && self.0 < 29 * self.1
    }

    /// The same number of pictures on every boundary.
    fn divides_the_grid(self) -> bool {
        self.0.is_multiple_of(30 * self.1)
    }

    /// How many pictures the rounding of their times takes to repeat.
    fn period(self) -> u64 {
        let (mut a, mut b) = (self.0, 1000 * self.1);
        while b > 0 {
            (a, b) = (b, a % b);
        }
        self.0 / a
    }

    /// [`edges`] of this file's pictures.
    fn edges(self, from: u64) -> Vec<u64> {
        let per_ms = |ms: u64| ms * self.0 / (1000 * self.1);
        let pictures = per_ms(from).saturating_sub(2)..=per_ms(from + 100 + 33) + 2;
        edges(pictures.map(|k| self.ms(k)), from)
    }
}

/// The positions in `from..=from + 100` a play tells apart, for pictures at
/// `times`: each picture's own time, 1 ms either side of it, and 33 ms before
/// it (where a pause reports it). Every ms between plays as one of them.
fn edges(times: impl IntoIterator<Item = u64>, from: u64) -> Vec<u64> {
    let near = |ms: u64| [ms.saturating_sub(33), ms.saturating_sub(1), ms, ms + 1];
    let at: BTreeSet<u64> = times.into_iter().flat_map(near).collect();
    at.range(from..=from + 100).copied().collect()
}

/// `f` of every rate and rounding, each on its own thread.
fn for_every_file(f: impl Fn(File) + Sync) {
    std::thread::scope(|s| {
        for (num, den) in RATES {
            for ms in [Ms::Down, Ms::Nearest] {
                let f = &f;
                s.spawn(move || f(File(num, den, ms)));
            }
        }
    });
}

/// Pictures at the times `at` gives (`None`: the end); a keyframe every 10th.
/// Every byte is its luma `level`, or the first four its number.
struct Pictures<F> {
    at: F,
    next: u64,
    rate: (u32, u32),
    length_ms: u64,
    level: Option<u8>,
}

impl<F: Fn(u64) -> Option<u64> + Send> MediaStream for Pictures<F> {
    fn duration_ms(&self) -> u64 {
        self.length_ms
    }
    fn seek(&mut self, ms: u64) -> Result<(), DecoderError> {
        let later = |k: &u64| (self.at)(*k).is_none_or(|at| at > ms);
        let (mut from, mut to) = (0, 1 << 20); // the first picture after `ms`
        while from < to {
            let k = (from + to) / 2;
            if later(&k) { to = k } else { from = k + 1 }
        }
        self.next = from.saturating_sub(1) / 10 * 10;
        Ok(())
    }
}

impl<F: Fn(u64) -> Option<u64> + Send> VideoStream for Pictures<F> {
    fn next_frame(&mut self) -> Result<Option<DecodedVideoFrame>, DecoderError> {
        let k = self.next;
        self.next += 1;
        let mut data = vec![self.level.unwrap_or(0); 12];
        if self.level.is_none() {
            data[..4].copy_from_slice(&(k as u32).to_le_bytes());
        }
        Ok((self.at)(k).map(|timestamp_ms| DecodedVideoFrame {
            data,
            width: 4,
            height: 2,
            stride: 4,
            timestamp_ms,
            pixel_format: PixelFormat::Nv12,
            gpu: None,
        }))
    }
    fn width(&self) -> u32 {
        4
    }
    fn height(&self) -> u32 {
        2
    }
    fn frame_rate(&self) -> (u32, u32) {
        self.rate
    }
}

/// One boundary: the picture, the Q8 weight of the next one blended in, the
/// media sample its block starts with (`None`: silence), and the sum of the
/// whole block (FNV-1a).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Out {
    picture: u32,
    blend: u32,
    sound: Option<i64>,
    block: u64,
}

/// What went out, and how many boundaries had when a re-anchor jumped the
/// grid ahead (no other step does).
#[derive(Default)]
struct Boundaries(Vec<Out>, Option<usize>, i64);

const FNV: u64 = 0xcbf2_9ce4_8422_2325;

fn fnv(sum: u64, value: u64) -> u64 {
    (sum ^ value).wrapping_mul(0x0100_0000_01b3)
}

impl Boundaries {
    fn put(&mut self, video: &PacedFrame, blend: u32, audio: &[AudioFrame], stamp: i64) {
        if self.2 > 0 && stamp > self.2 + b(2) {
            self.1 = Some(self.0.len());
        }
        self.2 = stamp;
        let nv12 = video.video.expect_cpu();
        let samples = audio.iter().flat_map(|a| &a.data);
        self.0.push(Out {
            picture: u32::from_le_bytes([nv12[0], nv12[1], nv12[2], nv12[3]]),
            blend,
            sound: audio.first().and_then(|a| dec(a.data[0])),
            block: samples.fold(FNV, |sum, s| fnv(sum, u64::from(s.to_bits()))),
        });
    }
}

impl PacedSink for Boundaries {
    fn emit(&mut self, video: &PacedFrame, audio: &[AudioFrame], stamp: i64, _: i64) {
        self.put(video, 0, audio, stamp);
    }
    fn emit_blended(
        &mut self,
        video: &PacedFrame,
        blend: FrameBlend,
        audio: &[AudioFrame],
        stamp: i64,
        _: i64,
    ) {
        self.put(video, blend.weight_q8, audio, stamp);
    }
}

/// A song of `file`, 3 h long.
fn producer(file: File) -> Producer {
    length(file, 3 * 3_600_000, 3 * 3_600_000)
}

fn length(file: File, length_ms: u64, sound_ms: i64) -> Producer {
    let video = Pictures {
        at: move |k| Some(file.ms(k)).filter(|ms| *ms < length_ms),
        next: 0,
        rate: (file.0 as u32, file.1 as u32),
        length_ms,
        level: None,
    };
    Producer::of(Box::new(video), sound_ms * 48)
}

/// Let `song` play `part` from `ms`.
fn from(song: &mut Producer, part: Part, ms: u64) {
    let from = start_song(&mut song.decoder, (Some(ms), part), 1).expect("starts");
    song.items = DecodeProducer::new(from);
    song.start = (from, part);
}

/// The boundaries up to the `n`th after a seek to `ms`, read at boundary `at`
/// of a play, from its first picture on (nothing before it: no pre-roll here).
fn sought(file: File, (at, ms): (usize, u64), n: usize) -> Vec<Out> {
    let mut out = Boundaries::default();
    let script = [(at, Cmd::Seek(ms)), (at + n, Cmd::Skip)];
    emit_loop(&mut producer(file), &script, &mut out);
    out.0.split_off(at - 1)
}

/// The same for a play of `part` from `ms` (a ▶ after a pause too: it is a
/// Play at the position the pause reported).
fn started(file: File, part: Part, ms: u64, n: usize) -> Vec<Out> {
    let mut song = producer(file);
    from(&mut song, part, ms);
    let mut out = Boundaries::default();
    emit_loop(&mut song, &[(n + 1, Cmd::Skip)], &mut out);
    out.0
}

/// Every seek of the sweep: the edges of 101 ms, each at the phase of the grid
/// its ms gives (the three phases all come up).
fn seeks(file: File) -> impl Iterator<Item = (usize, u64)> {
    let edges = file.edges(5_100).into_iter();
    edges.map(|ms| (3 + ms as usize % 3, ms))
}

/// What pauses report: the picture's time less the pacer's lead. One for each
/// rounding of a picture's time, or 12 spread over them (29.97 fps has 30,
/// 119.88 fps 120; every resume of those stuttered before #381).
fn pauses(file: File) -> impl Iterator<Item = u64> {
    let period = file.period();
    let n = period.min(12);
    (0..n).map(move |i| file.ms(100 + i * period / n) - 33)
}

/// How long each of them plays: past where 29.97 fps crosses its boundary.
const BOUNDARIES: usize = 45;

/// Whether the pictures step on evenly: any two stretches of the same number
/// of boundaries move on by the same number of pictures, give or take one.
/// Every steady rate does, whatever its phase to the grid.
fn is_even(out: &[Out]) -> bool {
    let at: Vec<i64> = out.iter().map(|o| i64::from(o.picture)).collect();
    (1..at.len()).all(|len| {
        let moved = at.windows(len + 1).map(|w| w[len] - w[0]);
        moved.clone().max() <= moved.min().map(|least| least + 1)
    })
}

/// The sound's time less the picture's (ms), the blend counted, per boundary.
fn leads(file: File, out: &[Out]) -> Vec<f64> {
    let lead = |o: &Out| {
        let at = file.exact_ms(o.picture);
        let next = file.exact_ms(o.picture + 1);
        let seen = at + (next - at) * f64::from(o.blend) / 256.0;
        Some(o.sound? as f64 / 48.0 - seen)
    };
    out.iter().filter_map(lead).collect()
}

/// No step of the picture is seen: the pictures come evenly, or what the blend
/// shows stays with the sound.
fn assert_smooth(file: File, out: &[Out], what: &str) {
    if file.is_blended() {
        let lead = leads(file, out);
        let most = lead.iter().copied().fold(f64::MIN, f64::max);
        let least = lead.iter().copied().fold(f64::MAX, f64::min);
        assert!(most - least < 1.3, "{file:?} {what}: {least} to {most} ms");
    } else {
        let at: Vec<u32> = out.iter().map(|o| o.picture).collect();
        assert!(is_even(out), "{file:?} {what}: {at:?}");
    }
}

#[test]
fn a_seek_to_any_ms_plays_on_smoothly() {
    for_every_file(|file| {
        for (at, ms) in seeks(file) {
            let out = sought(file, (at, ms), BOUNDARIES);
            assert_smooth(file, &out, &format!("sought to {ms}"));
        }
    });
}

#[test]
fn a_start_at_any_ms_and_a_resume_play_on_smoothly() {
    for_every_file(|file| {
        // The pacer does not tell them apart from a seek.
        for ms in file.edges(5_100).into_iter().chain(pauses(file)) {
            let out = started(file, SONG, ms, BOUNDARIES);
            assert_smooth(file, &out, &format!("from {ms}"));
        }
    });
}

/// The sound of every seek of the sweep, recorded before #381: the sum of its
/// blocks for times rounded down and to the nearest.
const SOUGHT_SOUND: [(u64, [u64; 2]); 11] = [
    (15, [0x08af_2009_dc7e_34ac, 0x08af_2009_dc7e_34ac]),
    (120_000, [0xe907_7209_3e7a_7aa9, 0x09c8_7bc2_c22f_9ea9]),
    (120, [0x5c6d_5275_96a6_bf18, 0x5b7b_88aa_3cfb_9f18]),
    (24_000, [0xdf8d_247c_5679_8ac5, 0x5173_8545_21a7_eac5]),
    (24, [0x4733_e55a_2402_86c5, 0xcc4d_f170_199b_66c5]),
    (25, [0x81f5_2647_c589_b248, 0x81f5_2647_c589_b248]),
    (30_000, [0xed20_af46_a978_53d2, 0x18a6_5978_9164_cbd2]),
    (30, [0x988b_d224_941c_0e29, 0xefae_39e3_7721_6229]),
    (50, [0xfa48_5f50_8066_c53f, 0xfa48_5f50_8066_c53f]),
    (60_000, [0x2a8e_4d77_9038_1a13, 0x7a10_24f3_67fc_fe13]),
    (60, [0x06e1_d06e_898f_3886, 0xbb25_90ff_a264_e886]),
];

#[test]
fn no_sample_of_a_song_moves_after_a_seek() {
    for_every_file(|file| {
        let blocks = seeks(file).flat_map(|to| sought(file, to, BOUNDARIES));
        let sum = blocks.fold(FNV, |sum, o| fnv(sum, o.block));
        let (_, was) = SOUGHT_SOUND.iter().find(|r| r.0 == file.0).expect("a row");
        assert_eq!(sum, was[file.2 as usize], "{file:?}");
    });
}

/// The pictures and weights of every seek of the sweep for the blended rates,
/// recorded before #381: the blend is as it was.
const SOUGHT_BLEND: [(u64, [u64; 2]); 3] = [
    (24_000, [0xa15a_bc92_203c_d661, 0x1954_fe15_abba_c948]),
    (24, [0x3974_b42b_591f_8ea8, 0x42be_696a_82db_3065]),
    (25, [0xf419_bb62_4749_04cd, 0xf419_bb62_4749_04cd]),
];

#[test]
fn the_blend_after_a_seek_is_as_it_was() {
    for_every_file(|file| {
        if let Some((_, was)) = SOUGHT_BLEND.iter().find(|row| row.0 == file.0) {
            let out = seeks(file).flat_map(|to| sought(file, to, BOUNDARIES));
            let sum = out.fold(FNV, |sum, o| fnv(sum, pictures(&o)));
            assert_eq!(sum, was[file.2 as usize], "BLEND {file:?} {sum:#x}");
        }
    });
}

/// The picture and its blend as one number.
fn pictures(o: &Out) -> u64 {
    u64::from(o.picture) << 8 | u64::from(o.blend)
}

/// How long a play from 0:00 is compared: 10 s, past where the pattern of
/// every steady rate repeats (24 fps: 15 boundaries).
const FROM_ZERO_BOUNDARIES: usize = 300;

/// 23.976 fps drifts through the grid once in 41.7 s: its play from 0:00 is
/// compared over the whole drift.
const DRIFT_BOUNDARIES: usize = 1_300;

/// A play from 0:00 as recorded before #381 (23.976 fps over its drift, the
/// others over 10 s): the sum of the pictures and their blend weights, for
/// times rounded down. 29.97, 59.94 and 119.88 fps are left out: they
/// stuttered (the next test).
const FROM_ZERO: [(u64, u64); 8] = [
    (15, 0x0bd1_9cba_e41c_0d15),
    (24_000, 0xf258_3947_582c_ce8a),
    (24, 0x0568_8fa7_6f5f_2b65),
    (25, 0x7da6_c23f_3473_ccf9),
    (30, 0xd060_836c_cf69_0f15),
    (50, 0xdc4d_7011_7a09_bf15),
    (60, 0x06b3_3c5f_64b3_4f15),
    (120, 0xc187_1f2c_6fbf_5315),
];

/// The sum of the blocks of the first 10 s, one for every file.
const FROM_ZERO_SOUND: u64 = 0xeb47_152a_94ee_3819;

#[test]
fn a_play_from_the_start_is_as_it_was() {
    for_every_file(|file| {
        let drifts = file.0 == 24_000;
        let n = if drifts {
            DRIFT_BOUNDARIES
        } else {
            FROM_ZERO_BOUNDARIES
        };
        let out = started(file, SONG, 0, n);
        let sum = |of: fn(&Out) -> u64, n| out[..n].iter().fold(FNV, |sum, o| fnv(sum, of(o)));
        assert_eq!(
            sum(|o| o.block, FROM_ZERO_BOUNDARIES),
            FROM_ZERO_SOUND,
            "{file:?}"
        );
        let was = FROM_ZERO.iter().find(|row| row.0 == file.0);
        if let (Some((_, was)), Ms::Down) = (was, file.2) {
            assert_eq!(sum(pictures, n), *was, "{file:?}");
        }
    });
    let shown = |fps| -> Vec<(u32, u32)> {
        let out = started(File(fps, 1, Ms::Down), SONG, 0, 7);
        out.iter().map(|o| (o.picture, o.blend)).collect()
    };
    let blended = [
        (0, 0),
        (0, 213),
        (1, 170),
        (2, 128),
        (3, 85),
        (4, 42),
        (5, 0),
    ];
    assert_eq!(shown(25), blended);
    assert_eq!(
        shown(50).iter().map(|o| o.0).collect::<Vec<_>>(),
        [0, 1, 3, 5, 6, 8, 10]
    );
}

/// From 0:00: 29.97 fps passed over pictures for nothing where its pictures
/// drift through the rounding (from 0.4 s on, and 34 s in where they cross the
/// grid: 19 in 80 s), and a 30 fps file with whole-ms times (VP9) one in
/// three. The 1 200 boundaries hold the first of its crossings (the second
/// is 67 s in) and its two repeats.
#[test]
fn a_play_from_the_start_passes_no_picture_over() {
    std::thread::scope(|s| {
        for ms in [Ms::Down, Ms::Nearest] {
            for (num, den, boundaries, repeats) in [(30_000, 1001, 1_200, 2), (30, 1, 90, 0)] {
                s.spawn(move || {
                    let out = started(File(num, den, ms), SONG, 0, boundaries);
                    let steps = || out.windows(2).map(|w| w[1].picture - w[0].picture);
                    assert!(steps().all(|step| step <= 1), "{num} {ms:?}");
                    assert_eq!(
                        steps().filter(|step| *step == 0).count(),
                        repeats,
                        "{num} {ms:?}"
                    );
                });
            }
            let out = started(File(60, 1, ms), SONG, 0, 90);
            assert!(
                out.windows(2).all(|w| w[1].picture - w[0].picture == 2),
                "{ms:?}"
            );
        }
    });
}

/// Each test reads the file's own time: nothing adds up over a long one. (The
/// marks of the mock's sound end before 2 h, so no blended rate here.)
#[test]
fn two_hours_into_a_file_the_pictures_still_come_evenly() {
    for_every_file(|file| {
        if file.is_blended() {
            return;
        }
        for ms in file.edges(7_200_000) {
            let out = started(file, SONG, ms, BOUNDARIES);
            assert_smooth(file, &out, &format!("from {ms}"));
        }
    });
}

/// The next song starts on a pacer whose last one, 29.97 fps, was past its
/// crossing (where a picture is due at its own time).
#[test]
fn a_song_after_a_drifting_one_plays_as_on_a_fresh_pacer() {
    let drifting = File(30_000, 1001, Ms::Down);
    let songs = [
        (drifting, 0),
        (drifting, 5_133),
        (File(30, 1, Ms::Down), 5_133),
    ];
    std::thread::scope(|s| {
        for (next, ms) in songs {
            s.spawn(move || after_the_drifting_one(drifting, (next, ms)));
        }
    });
}

/// [`a_song_after_a_drifting_one_plays_as_on_a_fresh_pacer`] for one song.
fn after_the_drifting_one(drifting: File, (next, ms): (File, u64)) {
    let fresh = started(next, SONG, ms, 60);
    for at in 40..46 {
        let (mut pacer, clk) = anchored();
        let cut = [(at, Cmd::Skip)];
        emit_on(
            &mut pacer,
            &clk,
            &mut producer(drifting),
            &cut,
            &mut Boundaries::default(),
        );
        pacer.anchor();
        let mut song = producer(next);
        from(&mut song, SONG, ms);
        let mut out = Boundaries::default();
        emit_on(&mut pacer, &clk, &mut song, &[(61, Cmd::Skip)], &mut out);
        assert_eq!(out.0, fresh, "{next:?} from {ms} at {at}");
    }
}

/// Served ten slots late for over a second the pacer re-anchors on the next
/// picture, which starts a new phase: before, in and after the crossing of
/// 29.97 fps (its 41st boundary), each at three phases of the grid.
#[test]
fn a_lag_re_anchor_keeps_the_pictures_even() {
    for_every_file(|file| {
        if file.is_blended() {
            return;
        }
        for at in [2, 3, 4, 10, 11, 12, 18, 19, 20] {
            let mut out = Boundaries::default();
            let script = [(at, Cmd::Lag), (90, Cmd::Skip)];
            let (pacer, _) = emit_loop(&mut producer(file), &script, &mut out);
            assert_eq!(pacer.stats().resyncs, 1, "one re-anchor");
            assert_eq!(underruns(&pacer), (0, 0, 0, 0));
            let (before, after) = out.0.split_at(out.1.expect("a jump"));
            assert_smooth(file, before, &format!("late from {at}, before"));
            assert_smooth(file, after, &format!("late from {at}, after"));
            // It goes on with the next picture.
            let step = after[0].picture - before[before.len() - 1].picture;
            let most = file.0.div_ceil(30 * file.1) as u32;
            assert!(
                (1..=most).contains(&step),
                "{file:?} late from {at}: {step}"
            );
        }
    });
}

/// A file of varying rate (gaps of 5 to 100 ms, and once a picture 30 ms
/// before the one ahead of it): each boundary shows the newest picture whose
/// time has come, at most 1 ms before it, and never one before it again.
#[test]
fn a_varying_rate_shows_each_picture_at_its_time() {
    let gap = |k: u64| 5 + k * k * 31 % 96;
    let mut times: Vec<u64> = (0..2_000)
        .scan(0, |at, k| {
            *at += gap(k);
            Some(*at)
        })
        .collect();
    // Past every start below (5 200 ms is about picture 100).
    times[110] = times[109] - 30;
    let length_ms = 60_000;
    for ms in edges(times.iter().copied(), 5_100) {
        let at = times.clone();
        let video = Pictures {
            at: move |k| at.get(k as usize).copied().filter(|ms| *ms < length_ms),
            next: 0,
            rate: (30, 1),
            length_ms,
            level: None,
        };
        let mut song = Producer::of(Box::new(video), length_ms as i64 * 48);
        from(&mut song, SONG, ms);
        let mut out = Boundaries::default();
        let (pacer, _) = emit_loop(&mut song, &[(61, Cmd::Skip)], &mut out);
        assert_eq!(underruns(&pacer), (0, 0, 0, 0));
        assert!(out.0.windows(2).all(|w| w[0].picture <= w[1].picture));
        assert!(out.0.iter().any(|o| o.picture > 110), "past the step back");
        for o in &out.0 {
            let now = o.sound.expect("sound") as f64 / 48.0;
            let k = o.picture as usize;
            let this = times[k];
            let waiting = times[k + 1..k + 6].iter().min().expect("more");
            assert!(this as f64 <= now + 1.02, "from {ms}: {this} at {now}");
            assert!(
                *waiting as f64 > now - 0.02,
                "from {ms}: {waiting} waits at {now}"
            );
        }
    }
}

/// From its third boundary on an item's pictures come as a song's do, and
/// with their sound: it led them by up to 32 ms after a start between two.
/// Its sound waits for the grid, so each ms of a slot starts it otherwise:
/// every third ms of one slot, and its edges.
#[test]
fn an_item_started_or_resumed_at_any_ms_plays_on_with_its_sound() {
    for_every_file(|file| {
        let slot = 5_100..=5_133;
        let edges = file.edges(5_100).into_iter().filter(|ms| slot.contains(ms));
        let mut starts: BTreeSet<u64> = slot.clone().step_by(3).chain(edges).collect();
        starts.extend(pauses(file));
        for ms in starts {
            let out = &started(file, ITEM, ms, BOUNDARIES)[2..];
            assert_smooth(file, out, &format!("item from {ms}"));
            if file.divides_the_grid() {
                let off = leads(file, out)
                    .into_iter()
                    .map(f64::abs)
                    .fold(0.0, f64::max);
                assert!(off <= 1.02, "{file:?} from {ms}: {off} ms");
            }
        }
    });
}

#[test]
fn an_item_from_its_files_start_is_as_a_song() {
    for_every_file(|file| {
        let song = started(file, SONG, 0, 60);
        assert_eq!(started(file, ITEM, 0, 60), song, "{file:?}");
    });
}

/// A white item from a start between two pictures to an end point between two:
/// at every boundary the picture and the sound are at the same point of the
/// fades, and both are over at the end.
#[test]
fn the_fades_of_picture_and_sound_stay_together() {
    const WHITE: u8 = 235;
    // A picture every 33.3 ms, or slides at 0, 7 and 60 s.
    let film: fn(u64) -> Option<u64> = |k| Some(File(30, 1, Ms::Down).ms(k));
    let slides: fn(u64) -> Option<u64> = |k| [0, 7_000, 60_000].get(k as usize).copied();
    for (at, start, end, waits) in [
        (film, 5_112, 8_000, 592),
        (film, 5_132, 8_017, 1_552),
        (film, 5_100, 8_033, 0),
        (film, 0, 3_010, 0),
        (slides, 5_012, 9_000, 576), // 1 988 ms to a slide, 12 to the grid
        (slides, 5_050, 9_000, 800),
    ] {
        let video = Pictures {
            at,
            next: 0,
            rate: (30, 1),
            length_ms: 60_000,
            level: Some(WHITE),
        };
        let mut item = Producer::of(Box::new(video), 60_000 * 48);
        let trim = Trim {
            start_ms: Some(start).filter(|ms| *ms > 0),
            end_ms: Some(end),
        };
        from(
            &mut item,
            Part {
                trim,
                fade_ms: 1_000,
                still: false,
                item: None,
                xfade_ms: 0,
                hold_end: false,
                place: sp_core::fit::Place::Target,
            },
            start,
        );
        let mut rec = Rec::default();
        let (pacer, over) = emit_loop(&mut item, &[], &mut rec);
        assert_eq!(underruns(&pacer), (0, 0, 0, 0));
        let sound: Vec<f32> = rec.blocks.iter().flat_map(|(_, b)| b.clone()).collect();
        // Its first sample is 0 (the rise, or the fade).
        let first = sound.iter().position(|s| *s != 0.0).expect("sound") - 1;
        assert_eq!(first, waits, "{start}: samples of silence");
        let last = first + (end - start) as usize * 48;
        assert!(sound[last - 1] > 0.0 && sound[last..].iter().all(|s| *s == 0.0));
        let End::Natural(boundaries) = over else {
            panic!("{over:?}");
        };
        // The last picture is the last one before the end; what is left of the
        // sound (under a slot) leaves under it.
        assert_eq!(rec.blocks.len(), boundaries + 1);
        let sounding = last.div_ceil(1_600);
        assert!(
            (boundaries..=boundaries + 1).contains(&sounding),
            "{start} to {end}"
        );
        for (n, shown) in rec.shown.iter().enumerate().take(boundaries).skip(1) {
            let at = n * 1_600;
            let heard = sound[at] / enc(start as i64 * 48 + (at - first) as i64);
            let seen = f32::from(*shown as u8 - 16) / f32::from(WHITE - 16);
            assert!((heard - seen).abs() < 0.01, "{start}, {n}: {heard} {seen}");
        }
    }
}
