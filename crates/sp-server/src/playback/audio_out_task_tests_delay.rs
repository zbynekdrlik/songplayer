//! #289 step 4: the outputs task moves the delays to the stamp and keeps an
//! ASIO / Dante output running while its own entry is rewritten.

use super::*;
use crate::db::models::{get_setting, set_setting};
use crate::playback::asio_out::{AsioSnapshot, AsioStatus, OutputDelay};
use crate::playback::audio_out_config::parse_stored;
use sp_core::audio_outputs::AsioDest;

/// The list older versions read, and today's.
const OLD: &str = "audio_outputs";
const NEW: &str = "audio_outputs_stamp";

async fn pool() -> SqlitePool {
    let pool = crate::db::create_memory_pool().await.unwrap();
    crate::db::run_migrations(&pool).await.unwrap();
    pool
}

fn asio(sink: &RunningOutput) -> Arc<AsioOut> {
    match &sink.sink {
        Some(OutputSink::Asio(out)) => out.clone(),
        _ => panic!("an ASIO sink"),
    }
}

/// The ASIO host's report that the output found its delay from the stamp.
fn report(out: &AsioOut, stamp_delay_ms: Option<f64>) {
    out.apply_remote(AsioSnapshot {
        state: "running",
        reason: None,
        status: AsioStatus {
            stamp_delay_ms,
            ..AsioStatus::default()
        },
        blocks_sent: 1,
        blocks_dropped: 0,
    });
}

#[tokio::test]
async fn an_old_card_settles_in_the_list_and_never_stops() {
    let pool = pool().await;
    let mut card = OutputEntry::asio(
        "out-3",
        "SG",
        AsioDest {
            driver: "Waves SoundGrid".into(),
            channels: [0, 1],
            loop_check: false,
        },
    );
    card.delay_ms = 25.0;
    let text = serde_json::to_string(&[card]).unwrap();
    set_setting(&pool, OLD, &text).await.unwrap();
    let outputs = AudioOutputs::new();
    let mut state = TaskState::default();
    let stored = async || {
        let raw = get_setting(&pool, NEW).await.unwrap();
        let e = parse_stored(raw.as_deref()).entries.remove(0);
        (e.delay_ms, e.hand_off_delay)
    };
    tick(&pool, &outputs, &mut state, &|_, _| {}).await;
    assert_eq!(stored().await, (25.0, true));
    let out = asio(&outputs.running()[0]);
    assert_eq!(out.delay(), OutputDelay::HandOff(25.0));
    // Passes while the device is not open change nothing.
    tick(&pool, &outputs, &mut state, &|_, _| {}).await;
    assert_eq!(stored().await, (25.0, true));
    // The device is known: the same output, its entry rewritten.
    report(&out, Some(110.312));
    tick(&pool, &outputs, &mut state, &|_, _| {}).await;
    assert_eq!(stored().await, (110.312, false));
    for _ in 0..2 {
        tick(&pool, &outputs, &mut state, &|_, _| {}).await;
        let now = outputs.running();
        assert!(Arc::ptr_eq(&asio(&now[0]), &out), "kept, never rebuilt");
        assert_eq!(now[0].entry.delay_ms, 110.312);
        assert!(!now[0].entry.hand_off_delay);
    }
    // A delay typed now is another output.
    let raw = get_setting(&pool, NEW).await.unwrap().unwrap();
    let typed = raw.replace("110.312", "120");
    set_setting(&pool, NEW, &typed).await.unwrap();
    tick(&pool, &outputs, &mut state, &|_, _| {}).await;
    let new = asio(&outputs.running()[0]);
    assert!(!Arc::ptr_eq(&new, &out));
    assert_eq!(new.delay(), OutputDelay::Stamp(120.0));
}

#[tokio::test]
async fn the_first_pass_moves_the_list_and_runs_it_so() {
    let pool = pool().await;
    let text = r#"[{"id":"out-2","name":"lv1","type":"vban","rate":48000,"delay_ms":7,"vban":{"host":"127.0.0.1","port":6980}}]"#;
    set_setting(&pool, OLD, text).await.unwrap();
    set_setting(&pool, "audio_low_latency", "true")
        .await
        .unwrap();
    let outputs = AudioOutputs::new();
    let mut state = TaskState::default();
    tick(&pool, &outputs, &mut state, &|_, _| {}).await;
    let s = outputs.status();
    assert_eq!((s[0].delay_ms, s[0].latency_ms), (22.0, 22.0));
    // What an older version reads stays as it was.
    assert_eq!(get_setting(&pool, OLD).await.unwrap().unwrap(), text);
    let low = get_setting(&pool, "audio_low_latency").await.unwrap();
    assert_eq!(low.as_deref(), Some("true"));
    let first = outputs.running();
    tick(&pool, &outputs, &mut state, &|_, _| {}).await;
    let (Some(OutputSink::Vban(a)), Some(OutputSink::Vban(b))) =
        (&first[0].sink, &outputs.running()[0].sink)
    else {
        panic!("VBAN sinks")
    };
    assert!(Arc::ptr_eq(a, b));
}

/// The delays are moved only once the list they stand in was written: a
/// migration that failed leaves both for the next pass.
#[tokio::test]
async fn the_move_waits_for_a_migration_that_failed() {
    let pool = pool().await;
    for (k, v) in [("vban_enabled", "true"), ("vban_targets", "127.0.0.1:6980")] {
        set_setting(&pool, k, v).await.unwrap();
    }
    // Only the list the migration writes is refused; the rest can be read.
    sqlx::query(
        "CREATE TRIGGER no_list BEFORE INSERT ON settings WHEN NEW.key = 'audio_outputs' \
         BEGIN SELECT RAISE(ABORT, 'refused'); END",
    )
    .execute(&pool)
    .await
    .unwrap();
    let outputs = AudioOutputs::new();
    let mut state = TaskState::default();
    tick(&pool, &outputs, &mut state, &|_, _| {}).await;
    assert_eq!((state.migrated, state.seeded), (false, false));
    sqlx::query("DROP TRIGGER no_list")
        .execute(&pool)
        .await
        .unwrap();
    tick(&pool, &outputs, &mut state, &|_, _| {}).await;
    assert_eq!((state.migrated, state.seeded), (true, true));
    assert_eq!(outputs.running().len(), 1);
}
