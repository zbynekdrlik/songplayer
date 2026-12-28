//! #279 P3a: the producer lease and the pipelines' table
//! (`gpu_resident.rs`), on Linux over a fake producer. Wired via
//! `#[cfg(test)] #[path = "gpu_resident_tests.rs"] mod tests;`.
//!
//! The table is process-wide: every test uses playlist ids of its own
//! (27_9xx), never another test's.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sp_decoder::DecodeMode;
use sp_gpu::RingStats;
use sp_gpu::probe::Vram;

use super::{
    Lease, Leased, PRODUCER_IDLE_RELEASE, PRODUCER_REBUILD_BACKOFF, PipelineGpu, Pipelines,
    Producer, RingStatus, note_song_path, pipelines, release_when_idle, song_ended, take_for_open,
};

/// A producer whose ring dies when the test says.
#[derive(Debug, Default)]
struct Fake {
    lost: AtomicBool,
    stats: RingStats,
    vram: Mutex<Option<Vram>>,
}

impl Producer for Fake {
    fn lost(&self) -> bool {
        self.lost.load(Ordering::Relaxed)
    }

    fn ring(&self) -> RingStats {
        self.stats
    }

    fn vram(&self) -> Option<Vram> {
        *self.vram.lock().unwrap()
    }
}

fn made() -> Result<Fake, String> {
    Ok(Fake::default())
}

/// A build the test must never see.
fn never() -> Result<Fake, String> {
    panic!("the lease built a producer it must not")
}

#[test]
fn the_lease_keeps_its_producer_across_songs() {
    let t0 = Instant::now();
    let mut lease = Lease::<Fake>::default();
    assert!(lease.held().is_none());
    let first = lease.take(t0, made);
    let Leased::Made(producer) = &first else {
        panic!("the first open makes the producer: {first:?}");
    };
    let later = lease.take(t0 + Duration::from_secs(5), never);
    let Leased::Kept(kept) = &later else {
        panic!("a later open keeps it: {later:?}");
    };
    assert!(Arc::ptr_eq(producer, kept), "the same producer");
    assert!(lease.held().is_some_and(|held| Arc::ptr_eq(held, producer)));
    assert!(first.producer().is_some() && later.producer().is_some());
}

#[test]
fn a_lost_producer_is_dropped_and_made_again_after_the_backoff() {
    assert_eq!(PRODUCER_REBUILD_BACKOFF, Duration::from_secs(30));
    let t0 = Instant::now();
    let mut lease = Lease::<Fake>::default();
    let Leased::Made(producer) = lease.take(t0, made) else {
        panic!("made");
    };
    producer.lost.store(true, Ordering::Relaxed);
    let at = t0 + Duration::from_secs(10);
    let lost = lease.take(at, never);
    assert!(matches!(lost, Leased::Lost), "{lost:?}");
    assert!(lost.producer().is_none());
    assert!(lease.held().is_none(), "the dead producer is let go");
    let waiting = lease.take(at + Duration::from_millis(29_999), never);
    match waiting {
        Leased::Waiting { retry_in } => assert_eq!(retry_in, Duration::from_millis(1)),
        other => panic!("the backoff runs: {other:?}"),
    }
    let again = lease.take(at + PRODUCER_REBUILD_BACKOFF, made);
    assert!(
        matches!(again, Leased::Made(_)),
        "made again at 30 s: {again:?}"
    );
}

#[test]
fn a_failed_build_waits_the_backoff_then_tries_again() {
    let t0 = Instant::now();
    let mut lease = Lease::<Fake>::default();
    let failed = lease.take(t0, || Err("no adapter".to_string()));
    match &failed {
        Leased::Failed(why) => assert_eq!(why, "no adapter"),
        other => panic!("a failed build: {other:?}"),
    }
    assert!(failed.producer().is_none());
    let waiting = lease.take(t0 + Duration::from_secs(29), never);
    assert!(matches!(waiting, Leased::Waiting { .. }), "{waiting:?}");
    assert!(waiting.producer().is_none());
    let made_now = lease.take(t0 + PRODUCER_REBUILD_BACKOFF, made);
    assert!(matches!(made_now, Leased::Made(_)), "{made_now:?}");
    let kept = lease.take(t0 + PRODUCER_REBUILD_BACKOFF, never);
    assert!(matches!(kept, Leased::Kept(_)), "no backoff left: {kept:?}");
}

#[test]
fn an_idle_producer_is_let_go_ten_minutes_after_the_pipeline_went_idle() {
    assert_eq!(PRODUCER_IDLE_RELEASE, Duration::from_secs(600));
    let min = |m: u64| Duration::from_secs(60 * m);
    let t0 = Instant::now();
    let mut lease = Lease::<Fake>::default();
    assert!(!lease.release_idle(t0), "nothing held");
    assert!(!lease.release_idle(t0 + min(30)), "still nothing held");
    let Leased::Made(_) = lease.take(t0, made) else {
        panic!("made");
    };
    // A 20 min song asks nothing; its end is the first idle heartbeat.
    let idle = t0 + min(20);
    assert!(!lease.release_idle(idle), "a long song is no idle time");
    let almost = idle + PRODUCER_IDLE_RELEASE - Duration::from_millis(1);
    assert!(!lease.release_idle(almost), "idle under 10 min keeps it");
    assert!(lease.held().is_some());
    assert!(lease.release_idle(idle + PRODUCER_IDLE_RELEASE), "let go");
    assert!(lease.held().is_none());
    assert!(
        !lease.release_idle(idle + 2 * PRODUCER_IDLE_RELEASE),
        "once"
    );
    let again = idle + 2 * PRODUCER_IDLE_RELEASE;
    assert!(
        matches!(lease.take(again, made), Leased::Made(_)),
        "no backoff after a release"
    );
    // An open between two idle stretches starts the idle time again.
    assert!(!lease.release_idle(again + min(1)), "idle from here");
    assert!(matches!(lease.take(again + min(8), never), Leased::Kept(_)));
    assert!(
        !lease.release_idle(again + min(12)),
        "idle again from here, 11 min after the first idle heartbeat"
    );
    assert!(!lease.release_idle(again + min(21)), "9 min idle");
    assert!(lease.release_idle(again + min(22)), "10 min idle");
}

#[test]
fn a_rings_status_rounds_its_vram_to_megabytes() {
    let stats = RingStats {
        slots: 20,
        in_use: 14,
        waits: 3,
        full: 1,
        dead: false,
        copy_us_p99: Some(410),
        vram_bytes: 20 * 12_441_600,
    };
    assert_eq!(
        RingStatus::of(stats),
        RingStatus {
            slots: 20,
            in_use: 14,
            waits: 3,
            full: 1,
            dead: false,
            copy_us_p99: Some(410),
            vram_mb: 249,
        }
    );
    let small = RingStats {
        vram_bytes: 3_110_400,
        dead: true,
        ..RingStats::default()
    };
    assert_eq!(RingStatus::of(small).vram_mb, 3);
    assert!(RingStatus::of(small).dead);
    assert_eq!(RingStatus::of(RingStats::default()).vram_mb, 0);
}

#[test]
fn the_table_lists_the_pipelines_that_decode_on_the_gpu_or_hold_a_producer() {
    let table = pipelines();
    let (decoding, holding, neither) = (27_901, 27_902, 27_903);
    table.set_gpu_decoding(decoding, true);
    let producer = Arc::new(Fake {
        stats: RingStats {
            slots: 2,
            vram_bytes: 6_220_800,
            ..RingStats::default()
        },
        ..Fake::default()
    });
    table.set_producer(holding, Some(&producer));
    table.set_gpu_decoding(neither, false);
    let mine: Vec<_> = table
        .status()
        .into_iter()
        .filter(|row| (27_901..=27_903).contains(&row.playlist_id))
        .collect();
    assert_eq!(mine.len(), 2, "{mine:?}");
    assert_eq!(
        (mine[0].playlist_id, mine[0].gpu_decoding),
        (decoding, true)
    );
    assert_eq!(mine[0].ring, None);
    assert_eq!(
        (mine[1].playlist_id, mine[1].gpu_decoding),
        (holding, false)
    );
    assert_eq!(mine[1].ring.map(|r| (r.slots, r.vram_mb)), Some((2, 6)));
    assert!(table.gpu_decoding(decoding));
    assert!(!table.gpu_decoding(holding));
    assert!(!table.gpu_decoding(27_999), "no row");
    drop(producer);
    assert!(
        table.status().iter().all(|row| row.playlist_id != holding),
        "a producer let go leaves no row behind"
    );
    table.forget(decoding);
    assert!(!table.gpu_decoding(decoding), "forgotten");
    table.set_producer::<Fake>(holding, None);
    table.forget(holding);
    table.forget(neither);
}

#[test]
fn a_songs_path_is_written_to_the_table() {
    let id = 27_904;
    note_song_path(id, true, true, Some("AV01"), (3840, 2160), None);
    assert!(pipelines().gpu_decoding(id));
    note_song_path(id, false, false, Some("AV01"), (3840, 2160), None);
    assert!(!pipelines().gpu_decoding(id), "a fall back mid-song");
    pipelines().forget(id);
}

#[test]
fn a_pipeline_s_song_with_no_producer_decodes_in_software() {
    let mut gpu = PipelineGpu::new(27_905);
    let t0 = Instant::now();
    let mut asked = 0;
    let mode = gpu.song_mode_with(t0, || {
        asked += 1;
        Err("no adapter".to_string())
    });
    assert_eq!(asked, 1, "the first song asks for the producer");
    assert!(matches!(mode, DecodeMode::Software), "a failed build");
    let never_made = || -> Result<sp_gpu::ProducerGpu, String> { panic!("the backoff runs") };
    assert!(
        matches!(
            gpu.song_mode_with(t0 + Duration::from_secs(29), never_made),
            DecodeMode::Software
        ),
        "the backoff: no producer asked for"
    );
    pipelines().set_gpu_decoding(27_905, true);
    assert!(
        pipelines()
            .status()
            .iter()
            .any(|row| row.playlist_id == 27_905)
    );
    drop(gpu);
    assert!(
        pipelines()
            .status()
            .iter()
            .all(|row| row.playlist_id != 27_905),
        "a pipeline that ended leaves no row"
    );
}

/// #279 P4: at each open, also of a producer kept, whose ring counts as had.
#[test]
fn a_song_the_card_has_no_memory_for_decodes_in_software() {
    let song = |used_mb, ring_mb: u64| {
        move || {
            Ok(Fake {
                stats: RingStats {
                    vram_bytes: ring_mb * 1024 * 1024,
                    ..RingStats::default()
                },
                vram: Mutex::new(Some(Vram {
                    budget_mb: 7_000,
                    used_mb,
                })),
                ..Fake::default()
            })
        }
    };
    let table = Pipelines::empty();
    let mut lease = Lease::<Fake>::default();
    let t0 = Instant::now();
    let mut open = |make: Box<dyn FnOnce() -> Result<Fake, String>>| {
        let leased = take_for_open(&mut lease, &table, 1, t0, make);
        let answer = match leased {
            Leased::Made(_) => "made",
            Leased::Kept(_) => "kept",
            Leased::NoRoom(vram) => {
                assert_eq!(vram.budget_mb, 7_000);
                assert!(leased.producer().is_none());
                assert!(lease.held().is_none(), "its memory is free again");
                assert!(table.status().is_empty());
                "no room"
            }
            _ => "?",
        };
        (answer, table.vram_refusals())
    };
    assert_eq!(open(Box::new(song(6_481, 0))), ("no room", 1));
    assert_eq!(open(Box::new(song(6_731, 250))), ("no room", 2));
    assert_eq!(open(Box::new(song(6_730, 250))), ("made", 2));
    assert_eq!(open(Box::new(never)), ("kept", 2));
}

#[test]
fn a_kept_producer_is_let_go_when_the_card_is_full() {
    let table = Pipelines::empty();
    let mut lease = Lease::<Fake>::default();
    let t0 = Instant::now();
    take_for_open(&mut lease, &table, 1, t0, made);
    let full = Vram {
        budget_mb: 1,
        used_mb: 1,
    };
    *lease.held().unwrap().vram.lock().unwrap() = Some(full);
    let leased = take_for_open(&mut lease, &table, 1, t0, never);
    assert!(matches!(leased, Leased::NoRoom(vram) if vram == full));
    assert!(lease.held().is_none());
    let next = take_for_open(&mut lease, &table, 1, t0, made);
    assert!(matches!(next, Leased::Made(_)), "no backoff: {next:?}");
    assert!(!release_when_idle(&mut lease, &table, 1, t0), "idle here");
    lease.release();
    take_for_open(&mut lease, &table, 1, t0, made);
    assert!(
        !release_when_idle(&mut lease, &table, 1, t0 + PRODUCER_IDLE_RELEASE),
        "the idle time starts afresh after a release"
    );
}

/// Review round 7: an idle pipeline lets its producer go 10 min after it
/// went idle, and its row forgets it, even while a reader still holds the
/// producer.
#[test]
fn an_idle_release_leaves_no_row_behind() {
    let table = Pipelines::empty();
    let mut lease = Lease::<Fake>::default();
    let t0 = Instant::now();
    let leased = take_for_open(&mut lease, &table, 1, t0, made);
    let reader = leased.producer().cloned().expect("made");
    drop(leased);
    assert!(
        !release_when_idle(&mut lease, &table, 1, t0),
        "idle from here"
    );
    let almost = t0 + PRODUCER_IDLE_RELEASE - Duration::from_millis(1);
    assert!(!release_when_idle(&mut lease, &table, 1, almost));
    assert_eq!(table.status().len(), 1, "still held");
    let at = t0 + PRODUCER_IDLE_RELEASE;
    assert!(release_when_idle(&mut lease, &table, 1, at), "let go");
    assert!(lease.held().is_none());
    let rows = table.status();
    assert!(rows.is_empty(), "the row forgot it: {rows:?}");
    drop(reader);
}

/// Review round 1: a song's end leaves its row decoding nothing.
#[test]
fn a_songs_end_clears_its_row() {
    let id = 27_910;
    pipelines().set_gpu_decoding(id, true);
    assert!(pipelines().gpu_decoding(id));
    song_ended(id);
    assert!(!pipelines().gpu_decoding(id), "the song is over");
    pipelines().forget(id);
}
