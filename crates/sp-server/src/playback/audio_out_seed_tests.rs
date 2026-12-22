//! #289 step 4: the stored outputs move once from "delay on top of a hidden
//! part" to "delay from the stamp". The instants themselves are proven where
//! the sound leaves: `vban_out_tests_instant.rs`, `asio_out_tests_instant.rs`.

use super::*;
use crate::db::models::{get_setting, set_setting};
use crate::playback::audio_out_config::load;

const VBAN: &str = r#""type":"vban","vban":{"host":"lv1.lan","port":6980,"stream_name":"sp-program","format":"int24"}"#;
const DANTE: &str = r#""type":"dante","dante":{"device":"songplayer-snv","ip":"10.77.7.107"}"#;
const ASIO: &str = r#""type":"asio","asio":{"driver":"Waves SoundGrid","channels":[0,1]}"#;

async fn pool() -> SqlitePool {
    let pool = crate::db::create_memory_pool().await.unwrap();
    crate::db::run_migrations(&pool).await.unwrap();
    pool
}

/// SNV's list of 22.12.2026, a card, and an entry of a later version.
fn list() -> String {
    format!(
        r#"[{{"id":"out-2","name":"lv1","enabled":false,"rate":48000,"delay_ms":0,"gain_db":-20.5,{VBAN}}},{{"id":"out-4","name":"Dante","rate":"network","delay_ms":0,{DANTE}}},{{"id":"out-5","name":"SG","delay_ms":25,{ASIO}}},{{"id":"out-6","name":"net",{VBAN}}},{{"id":"out-7","name":"x","type":"aes67"}}]"#
    )
}

fn delays(raw: &str) -> Vec<(String, f64, bool)> {
    parse_stored(Some(raw))
        .entries
        .into_iter()
        .map(|e| (e.id, e.delay_ms, e.hand_off_delay))
        .collect()
}

fn want(vban_48: f64, vban_96: f64) -> Vec<(String, f64, bool)> {
    [
        ("out-2", vban_48, false),
        ("out-4", 0.0, true),
        ("out-5", 25.0, true),
        ("out-6", vban_96, false),
    ]
    .map(|(id, ms, old)| (id.to_string(), ms, old))
    .to_vec()
}

#[test]
fn each_type_takes_its_hidden_part_and_a_card_waits_for_its_device() {
    let raw = list();
    let after = seeded(&raw, 96_000, false);
    // 66.6666, and with the padded converter 83.3333.
    assert_eq!(delays(&after), want(66.667, 83.333));
    // With the low-latency switch on: 15, and with 260 frames at 96 kHz.
    assert_eq!(delays(&seeded(&raw, 96_000, true)), want(15.0, 17.708));
    // Everything else stays: the off switch, the gain, the unknown entry.
    let e = &parse_stored(Some(&after)).entries[0];
    assert_eq!((e.enabled, e.gain_db), (false, -20.5));
    assert!(after.contains(r#"{"id":"out-7","name":"x","type":"aes67"}"#));
}

#[test]
fn what_cannot_be_read_stays_as_it_is() {
    for raw in ["", "{}", "nonsense", "[]", "[1]"] {
        assert_eq!(seeded(raw, 48_000, false), raw);
    }
    for item in [
        format!(r#"{{"id":"a","name":"a","delay_ms":"x",{VBAN}}}"#),
        format!(r#"{{"id":"a","name":"a","rate":7.5,{VBAN}}}"#),
    ] {
        let raw = format!("[{item}]");
        assert_eq!(seeded(&raw, 48_000, false), raw);
    }
}

/// Once: a second start converts nothing, an output added later keeps its
/// number, the old switch is gone and the old list is kept.
#[tokio::test]
async fn the_move_runs_exactly_once() {
    let pool = pool().await;
    set_setting(&pool, SETTING_AUDIO_NETWORK_RATE, "96000")
        .await
        .unwrap();
    set_setting(&pool, SETTING_AUDIO_OUTPUTS, &list())
        .await
        .unwrap();
    set_setting(&pool, LEGACY_LOW_LATENCY_KEY, "true")
        .await
        .unwrap();
    let (before, after) = seed_outputs(&pool).await.unwrap().expect("moved");
    assert_eq!(before, list());
    assert_eq!(delays(&after), want(15.0, 17.708));
    let get = |key: &'static str| get_setting(&pool, key);
    assert_eq!(
        get(SETTING_AUDIO_OUTPUTS).await.unwrap(),
        Some(after.clone())
    );
    assert_eq!(
        get(SETTING_AUDIO_OUTPUTS_BEFORE_STAMP).await.unwrap(),
        Some(list())
    );
    assert_eq!(get(LEGACY_LOW_LATENCY_KEY).await.unwrap(), None);
    assert_eq!(
        get(SETTING_AUDIO_DELAY_MODEL).await.unwrap().as_deref(),
        Some("stamp")
    );
    assert_eq!(seed_outputs(&pool).await.unwrap(), None);
    assert_eq!(get(SETTING_AUDIO_OUTPUTS).await.unwrap(), Some(after));
    let added = format!(r#"[{{"id":"out-9","name":"new","delay_ms":85,{VBAN}}}]"#);
    set_setting(&pool, SETTING_AUDIO_OUTPUTS, &added)
        .await
        .unwrap();
    assert_eq!(seed_outputs(&pool).await.unwrap(), None);
    assert_eq!(load(&pool).await.unwrap().entries[0].delay_ms, 85.0);
}

/// A box with no output yet: the first one added keeps its number.
#[tokio::test]
async fn an_empty_box_is_marked_and_nothing_added_later_is_moved() {
    let pool = pool().await;
    assert_eq!(seed_outputs(&pool).await.unwrap(), None);
    let added = format!(r#"[{{"id":"out-1","name":"new","delay_ms":85,{DANTE}}}]"#);
    set_setting(&pool, SETTING_AUDIO_OUTPUTS, &added)
        .await
        .unwrap();
    assert_eq!(seed_outputs(&pool).await.unwrap(), None);
    let e = load(&pool).await.unwrap().entries.remove(0);
    assert_eq!((e.delay_ms, e.hand_off_delay), (85.0, false));
}

/// A move that breaks in its middle leaves nothing behind, and meanwhile the
/// outputs run the converted list: no output plays at another instant.
#[tokio::test]
async fn a_broken_move_leaves_all_as_it_was_and_the_outputs_converted() {
    let pool = pool().await;
    set_setting(&pool, SETTING_AUDIO_NETWORK_RATE, "96000")
        .await
        .unwrap();
    set_setting(&pool, SETTING_AUDIO_OUTPUTS, &list())
        .await
        .unwrap();
    set_setting(&pool, LEGACY_LOW_LATENCY_KEY, "TRUE")
        .await
        .unwrap();
    // The marker, its last write but one, is refused.
    sqlx::query(
        "CREATE TRIGGER broken BEFORE INSERT ON settings WHEN NEW.key = 'audio_delay_model'
         BEGIN SELECT RAISE(ABORT, 'broken'); END",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert!(seed_outputs(&pool).await.is_err());
    let get = |key: &'static str| get_setting(&pool, key);
    assert_eq!(get(SETTING_AUDIO_OUTPUTS).await.unwrap(), Some(list()));
    assert_eq!(get(SETTING_AUDIO_OUTPUTS_BEFORE_STAMP).await.unwrap(), None);
    assert_eq!(
        get(LEGACY_LOW_LATENCY_KEY).await.unwrap().as_deref(),
        Some("TRUE")
    );
    let raw = present(&pool).await.unwrap();
    assert_eq!(
        (delays(&raw.0.unwrap()), raw.1),
        (want(15.0, 17.708), 96_000)
    );
    // The next pass, the database well again: the same list, stored.
    sqlx::query("DROP TRIGGER broken")
        .execute(&pool)
        .await
        .unwrap();
    let (_, after) = seed_outputs(&pool).await.unwrap().expect("moved");
    assert_eq!(delays(&after), want(15.0, 17.708));
    assert_eq!(present(&pool).await.unwrap().0, Some(after));
}

#[tokio::test]
async fn a_settled_delay_is_written_to_its_entry_alone() {
    let pool = pool().await;
    set_setting(&pool, SETTING_AUDIO_OUTPUTS, &list())
        .await
        .unwrap();
    let entry = |raw: &str, i: usize| parse_stored(Some(raw)).entries.remove(i);
    let flagged = entry(&seeded(&list(), 48_000, false), 1);
    // Not before the move itself is stored.
    assert!(!settle(&pool, &flagged, 84.312).await.unwrap());
    seed_outputs(&pool).await.unwrap();
    assert!(settle(&pool, &flagged, 84.312).await.unwrap());
    let raw = get_setting(&pool, SETTING_AUDIO_OUTPUTS)
        .await
        .unwrap()
        .unwrap();
    let mut expected = want(66.667, 66.667);
    expected[1] = ("out-4".into(), 84.312, false);
    assert_eq!(delays(&raw), expected);
    // Written: not again.
    assert!(!settle(&pool, &flagged, 84.312).await.unwrap());
    assert_eq!(settled(&raw, &entry(&raw, 1), 90.0), None, "counts right");
}

#[test]
fn an_entry_edited_meanwhile_keeps_what_the_operator_typed() {
    let raw = seeded(&list(), 48_000, false);
    let flagged = parse_stored(Some(&raw)).entries.remove(2);
    assert!(settled(&raw, &flagged, 110.0).is_some());
    let edited = [
        raw.replace("\"delay_ms\":25", "\"delay_ms\":26"),
        raw.replace("Waves SoundGrid", "DVS"),
        raw.replace("out-5", "out-8"),
    ];
    for raw in edited {
        assert_eq!(settled(&raw, &flagged, 110.0), None);
    }
    // A new name or gain is no other output.
    assert!(settled(&raw.replace("\"SG\"", "\"SG 2\""), &flagged, 110.0).is_some());
    // A figure no entry may have is not written.
    assert_eq!(settled(&raw, &flagged, 2_500.1), None);
}
