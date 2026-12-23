//! #233: the outputs task's plan (keep an unchanged entry — a new name only
//! relabels it — build a new or changed one, stop a removed or changed one; a
//! network-rate change rebuilds only the entries that follow the network) and
//! `apply` on real outputs: an unchanged output keeps its queue, a kept one
//! re-resolves on #210's 60 s cadence, a build error is named on its entry, a
//! built one starts its thread once (through the starter: no real thread on
//! the Windows job), one whose thread could not start is rebuilt on the next
//! pass, a stored value that is no list keeps what runs; the task
//! migrates — again on the next pass after a failure — and stops every
//! output at shutdown.

use super::*;
use crate::playback::audio_out::{OutputSink, RunningOutput, STATE_DISABLED, STATE_WAITING};
use crate::playback::audio_out_block::ProgramBlock;
use crate::playback::audio_out_config::OutputsSettings;
use crate::playback::vban_out::{VbanOut, VbanTake};
use sp_core::audio_outputs::{OutputEntry, RateChoice, VbanDest, VbanSampleFormat};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

fn entry(id: &str, rate: RateChoice) -> OutputEntry {
    let mut e = OutputEntry::vban(
        id,
        id,
        VbanDest {
            host: "127.0.0.1".into(),
            port: 6980,
            stream_name: "sp-program".into(),
            format: VbanSampleFormat::Int24,
        },
    );
    e.rate = rate;
    e
}

fn ran(e: &OutputEntry, built_rate: u32) -> RunningOutput {
    RunningOutput {
        entry: e.clone(),
        built_rate,
        sink: None,
        error: None,
    }
}

const FIXED: RateChoice = RateChoice::Fixed(48_000);
const NET: RateChoice = RateChoice::Network;

#[test]
fn an_unchanged_list_keeps_everything() {
    let (a, b) = (entry("out-1", FIXED), entry("out-2", NET));
    let p = plan(&[ran(&a, 48_000), ran(&b, 96_000)], &[a, b], 96_000);
    assert_eq!(
        p,
        Plan {
            steps: vec![Step::Keep(0), Step::Keep(1)],
            stop: vec![]
        }
    );
}

#[test]
fn an_added_entry_is_built_and_the_rest_kept_in_settings_order() {
    let (a, b, c) = (
        entry("out-1", FIXED),
        entry("out-2", FIXED),
        entry("out-3", FIXED),
    );
    let p = plan(&[ran(&a, 48_000), ran(&b, 48_000)], &[c, b, a], 96_000);
    assert_eq!(p.steps, vec![Step::Build, Step::Keep(1), Step::Keep(0)]);
    assert!(p.stop.is_empty());
}

#[test]
fn a_changed_entry_is_rebuilt_and_its_old_output_stopped() {
    let a = entry("out-1", FIXED);
    let mut a2 = a.clone();
    a2.delay_ms = 100.0;
    let p = plan(&[ran(&a, 48_000)], &[a2], 48_000);
    assert_eq!(
        p,
        Plan {
            steps: vec![Step::Build],
            stop: vec![0]
        }
    );
    let mut off = a.clone();
    off.enabled = false;
    assert_eq!(
        plan(&[ran(&a, 48_000)], &[off], 48_000).stop,
        vec![0],
        "a toggle rebuilds"
    );
}

#[test]
fn a_removed_entry_is_stopped() {
    let (a, b) = (entry("out-1", FIXED), entry("out-2", FIXED));
    let p = plan(
        &[ran(&a, 48_000), ran(&b, 48_000)],
        std::slice::from_ref(&b),
        48_000,
    );
    assert_eq!(
        p,
        Plan {
            steps: vec![Step::Keep(1)],
            stop: vec![0]
        }
    );
    assert_eq!(
        plan(&[ran(&a, 48_000)], &[], 48_000),
        Plan {
            steps: vec![],
            stop: vec![0]
        }
    );
}

#[test]
fn a_network_rate_change_rebuilds_only_the_entries_that_follow_it() {
    let (foh, net) = (entry("out-1", FIXED), entry("out-2", NET));
    let running = [ran(&foh, 48_000), ran(&net, 48_000)];
    let p = plan(&running, &[foh.clone(), net.clone()], 96_000);
    assert_eq!(
        p,
        Plan {
            steps: vec![Step::Keep(0), Step::Build],
            stop: vec![1]
        }
    );
    assert_eq!(build_rate(&net, 96_000), 96_000);
    assert_eq!(build_rate(&foh, 96_000), 48_000);
}

fn settings(entries: Vec<OutputEntry>, network_rate: u32) -> OutputsSettings {
    OutputsSettings {
        entries,
        network_rate,
        problems: vec!["p".into()],
        not_a_list: false,
    }
}

/// The starter of the tests: no thread.
fn no_thread(_: &OutputSink, _: &str) {}

fn vban(o: &RunningOutput) -> Arc<VbanOut> {
    match &o.sink {
        Some(OutputSink::Vban(out)) => out.clone(),
        Some(OutputSink::Asio(_) | OutputSink::Dante(..)) => {
            panic!("{} is an ASIO or Dante output", o.entry.id)
        }
        None => panic!("{} has no output", o.entry.id),
    }
}

#[tokio::test]
async fn apply_keeps_an_unchanged_output_when_another_is_added() {
    let outputs = AudioOutputs::new();
    let mut resolved = HashMap::new();
    let (a, b) = (entry("out-1", FIXED), entry("out-2", NET));
    apply(
        &outputs,
        settings(vec![a.clone(), b.clone()], 96_000),
        &mut resolved,
        &no_thread,
    )
    .await;
    let first = outputs.running();
    let sink_a = vban(&first[0]);
    assert!(sink_a.config().is_active(), "resolved at build");
    assert_eq!(
        sink_a.format().rate_hz(),
        48_000,
        "out-1 is fixed at 48 kHz"
    );
    assert_eq!(vban(&first[1]).format().rate_hz(), 96_000, "out-2 follows");
    assert_eq!((first[0].built_rate, first[1].built_rate), (48_000, 96_000));
    sink_a.push(ProgramBlock::silence(1));
    let c = entry("out-3", FIXED);
    apply(
        &outputs,
        settings(vec![a.clone(), b.clone(), c], 96_000),
        &mut resolved,
        &no_thread,
    )
    .await;
    let second = outputs.running();
    assert_eq!(second.len(), 3);
    assert!(
        Arc::ptr_eq(&sink_a, &vban(&second[0])),
        "out-1 kept: its thread, queue, counter"
    );
    assert!(
        Arc::ptr_eq(&vban(&first[1]), &vban(&second[1])),
        "out-2 kept"
    );
    assert_eq!(sink_a.queued(), 1, "its queue kept");
    assert_eq!(outputs.network_rate(), 96_000);
    assert_eq!(outputs.problems(), vec!["p".to_string()]);
    assert_eq!(resolved.len(), 3);

    let mut a2 = a.clone();
    a2.delay_ms = 100.0;
    apply(
        &outputs,
        settings(vec![a2, b], 96_000),
        &mut resolved,
        &no_thread,
    )
    .await;
    let third = outputs.running();
    assert!(
        !Arc::ptr_eq(&sink_a, &vban(&third[0])),
        "a changed entry is rebuilt"
    );
    assert_eq!(vban(&third[0]).timing().delay_100ns, 1_000_000);
    assert_eq!(
        sink_a.take_timeout(Duration::ZERO),
        VbanTake::Stopped,
        "the old one stopped, its queued block dropped: a changed output never \
         sends its old schedule next to its successor"
    );
    let c_out = vban(&second[2]);
    assert_eq!(
        c_out.take_timeout(Duration::ZERO),
        VbanTake::Stopped,
        "the removed one stopped"
    );
    assert!(
        !resolved.contains_key("out-3"),
        "a removed entry's resolve is forgotten"
    );
    assert!(
        resolved.contains_key("out-1"),
        "the rebuilt one resolved again"
    );
}

#[tokio::test]
async fn a_kept_output_re_resolves_on_the_60_s_cadence() {
    let outputs = AudioOutputs::new();
    let mut resolved = HashMap::new();
    let a = entry("out-1", FIXED);
    apply(
        &outputs,
        settings(vec![a.clone()], 48_000),
        &mut resolved,
        &no_thread,
    )
    .await;
    let out = vban(&outputs.running()[0]);
    // What the next apply must leave alone while the resolve is recent.
    let mut sentinel = out.config().as_ref().clone();
    sentinel.targets[0].addr = None;
    sentinel.targets[0].error = Some("sentinel".into());
    out.set_config(sentinel.clone());
    apply(
        &outputs,
        settings(vec![a.clone()], 48_000),
        &mut resolved,
        &no_thread,
    )
    .await;
    assert_eq!(*out.config(), sentinel, "resolved 0 s ago: not again");
    // As far as the cadence knows, never resolved: due now.
    resolved.remove("out-1");
    apply(
        &outputs,
        settings(vec![a], 48_000),
        &mut resolved,
        &no_thread,
    )
    .await;
    let cfg = out.config();
    assert!(cfg.is_active(), "re-resolved");
    assert_eq!(cfg.targets[0].error, None);
    assert!(resolved.contains_key("out-1"));
}

#[tokio::test]
async fn a_disabled_entry_runs_nothing_but_is_listed() {
    let outputs = AudioOutputs::new();
    let mut off = entry("out-1", FIXED);
    off.enabled = false;
    let mut resolved = HashMap::new();
    apply(
        &outputs,
        settings(vec![off], 48_000),
        &mut resolved,
        &no_thread,
    )
    .await;
    let list = outputs.running();
    assert_eq!(list.len(), 1);
    assert!(list[0].sink.is_none());
    assert_eq!(outputs.status()[0].state, STATE_DISABLED);
    assert!(resolved.is_empty(), "nothing resolved for it");
}

#[tokio::test]
async fn an_entry_vban_cannot_carry_is_named_on_its_line() {
    // Only a hand-made network rate reaches this (the stored one is always a
    // supported rate): the entry runs nothing and says why.
    let outputs = AudioOutputs::new();
    let net = entry("out-1", NET);
    apply(
        &outputs,
        settings(vec![net], 32_000),
        &mut HashMap::new(),
        &no_thread,
    )
    .await;
    let list = outputs.running();
    assert!(list[0].sink.is_none());
    assert_eq!(list[0].error.as_deref(), Some("VBAN carries no 32000 Hz"));
    let st = &outputs.status()[0];
    assert_eq!(
        (st.state, st.reason.as_deref()),
        (STATE_WAITING, Some("VBAN carries no 32000 Hz"))
    );
}

#[tokio::test]
async fn the_task_migrates_at_its_start_and_stops_every_output_at_shutdown() {
    let pool = crate::db::create_memory_pool().await.unwrap();
    crate::db::run_migrations(&pool).await.unwrap();
    for (k, v) in [
        ("vban_enabled", "true"),
        ("vban_stream_name", "sp-program"),
        ("vban_targets", "127.0.0.1:6980,127.0.0.1:6981"),
    ] {
        crate::db::models::set_setting(&pool, k, v).await.unwrap();
    }
    let outputs = Arc::new(AudioOutputs::new());
    let (shutdown, rx) = tokio::sync::broadcast::channel(1);
    let task = tokio::spawn(run_outputs_task(
        pool.clone(),
        outputs.clone(),
        rx,
        Arc::new(no_thread),
    ));
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while outputs.running().len() < 2 && std::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let list = outputs.running();
    assert_eq!(list.len(), 2, "both migrated targets run");
    assert_eq!(
        (list[0].entry.id.as_str(), list[1].entry.id.as_str()),
        ("out-1", "out-2")
    );
    assert_eq!(vban(&list[0]).format().rate_hz(), 48_000);
    assert!(
        crate::db::models::get_setting(&pool, "audio_outputs_stamp")
            .await
            .unwrap()
            .is_some(),
        "the list was written"
    );
    let _ = shutdown.send(());
    tokio::time::timeout(Duration::from_secs(20), task)
        .await
        .expect("the task ends at shutdown")
        .expect("the task did not panic");
    assert_eq!(
        vban(&list[1]).take_timeout(Duration::ZERO),
        VbanTake::Stopped
    );
}

#[test]
fn a_new_name_only_relabels_the_output() {
    let a = entry("out-1", FIXED);
    let mut renamed = a.clone();
    renamed.name = "FOH".into();
    assert!(same_but_name_or_gain(&a, &renamed));
    let mut moved = renamed.clone();
    moved.delay_ms = 100.0;
    assert!(
        !same_but_name_or_gain(&a, &moved),
        "any other field is a change"
    );
    assert_eq!(
        plan(&[ran(&a, 48_000)], &[renamed], 48_000),
        Plan {
            steps: vec![Step::Keep(0)],
            stop: vec![]
        }
    );
}

#[tokio::test]
async fn renaming_an_output_keeps_it_running_under_its_new_name() {
    let outputs = AudioOutputs::new();
    let mut resolved = HashMap::new();
    let a = entry("out-1", FIXED);
    apply(
        &outputs,
        settings(vec![a.clone()], 48_000),
        &mut resolved,
        &no_thread,
    )
    .await;
    let foh = vban(&outputs.running()[0]);
    foh.push(ProgramBlock::silence(1));
    let mut renamed = a;
    renamed.name = "FOH".into();
    apply(
        &outputs,
        settings(vec![renamed], 48_000),
        &mut resolved,
        &no_thread,
    )
    .await;
    assert!(
        Arc::ptr_eq(&foh, &vban(&outputs.running()[0])),
        "its thread, queue, counter"
    );
    assert_eq!(foh.queued(), 1);
    assert_eq!(outputs.status()[0].name, "FOH");
}

#[tokio::test]
async fn a_built_output_starts_its_thread_once_and_a_kept_one_never_again() {
    let started = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let seen = started.clone();
    let start = move |_: &OutputSink, id: &str| seen.lock().unwrap().push(id.to_string());
    let outputs = AudioOutputs::new();
    let mut resolved = HashMap::new();
    let (a, b) = (entry("out-1", FIXED), entry("out-2", FIXED));
    let mut off = entry("out-3", FIXED);
    off.enabled = false;
    apply(
        &outputs,
        settings(vec![a.clone(), off.clone()], 48_000),
        &mut resolved,
        &start,
    )
    .await;
    assert_eq!(
        *started.lock().unwrap(),
        vec!["out-1".to_string()],
        "a disabled entry starts nothing"
    );
    apply(
        &outputs,
        settings(vec![a, b, off], 48_000),
        &mut resolved,
        &start,
    )
    .await;
    assert_eq!(
        *started.lock().unwrap(),
        vec!["out-1".to_string(), "out-2".to_string()],
        "out-1 kept: not started again"
    );
}

#[tokio::test]
async fn a_stored_value_that_is_no_list_keeps_what_runs() {
    let pool = crate::db::create_memory_pool().await.unwrap();
    crate::db::run_migrations(&pool).await.unwrap();
    let list = serde_json::to_string(&vec![entry("out-1", FIXED)]).unwrap();
    crate::db::models::set_setting(&pool, "audio_outputs_stamp", &list)
        .await
        .unwrap();
    let outputs = AudioOutputs::new();
    let mut state = TaskState::default();
    tick(&pool, &outputs, &mut state, &no_thread).await;
    let foh = vban(&outputs.running()[0]);
    crate::db::models::set_setting(&pool, "audio_outputs_stamp", "not json")
        .await
        .unwrap();
    crate::db::models::set_setting(&pool, "audio_network_rate", "96000")
        .await
        .unwrap();
    tick(&pool, &outputs, &mut state, &no_thread).await;
    let running = outputs.running();
    assert_eq!(running.len(), 1, "never all outputs off");
    assert!(Arc::ptr_eq(&foh, &vban(&running[0])));
    assert_eq!(
        foh.take_timeout(Duration::ZERO),
        VbanTake::Idle,
        "not stopped"
    );
    let problems = outputs.problems();
    assert_eq!(problems.len(), 1);
    assert!(
        problems[0].starts_with("audio_outputs_stamp is not a JSON list"),
        "{problems:?}"
    );
    assert_eq!(outputs.network_rate(), 48_000, "nothing else applied");
}

#[tokio::test]
async fn a_failed_migration_is_tried_again_on_the_next_pass() {
    let pool = crate::db::create_memory_pool().await.unwrap();
    crate::db::run_migrations(&pool).await.unwrap();
    for (k, v) in [("vban_enabled", "true"), ("vban_targets", "127.0.0.1:6980")] {
        crate::db::models::set_setting(&pool, k, v).await.unwrap();
    }
    // The settings cannot be read on the first pass.
    sqlx::query("ALTER TABLE settings RENAME TO settings_away")
        .execute(&pool)
        .await
        .unwrap();
    let outputs = AudioOutputs::new();
    let mut state = TaskState::default();
    tick(&pool, &outputs, &mut state, &no_thread).await;
    assert!(!state.migrated, "it did not run");
    assert!(outputs.running().is_empty());
    sqlx::query("ALTER TABLE settings_away RENAME TO settings")
        .execute(&pool)
        .await
        .unwrap();
    tick(&pool, &outputs, &mut state, &no_thread).await;
    assert!(state.migrated);
    let running = outputs.running();
    assert_eq!(running.len(), 1, "migrated on the next pass");
    assert_eq!(running[0].entry.id, "out-1");
    assert_eq!(vban(&running[0]).format().rate_hz(), 48_000);
}

#[test]
fn an_output_whose_thread_could_not_start_is_rebuilt_on_the_next_pass() {
    // #233 review round 7: kept as unchanged, a failed start stayed silent
    // until the entry was edited or SongPlayer restarted.
    let a = entry("out-1", FIXED);
    let out = Arc::new(VbanOut::new());
    out.set_start_error(
        "the VBAN thread did not start: binding the UDP socket failed: denied".to_string(),
    );
    let failed = RunningOutput {
        entry: a.clone(),
        built_rate: 48_000,
        sink: Some(OutputSink::Vban(out)),
        error: None,
    };
    assert!(failed.start_failed());
    assert!(!ran(&a, 48_000).start_failed(), "no sink: nothing failed");
    assert_eq!(
        plan(&[failed], &[a], 48_000),
        Plan {
            steps: vec![Step::Build],
            stop: vec![0]
        }
    );
}

// #233 lane 3: ASIO entries in the task.

fn dvs(id: &str, driver: &str) -> OutputEntry {
    OutputEntry::asio(
        id,
        "DVS",
        sp_core::audio_outputs::AsioDest {
            driver: driver.into(),
            channels: [0, 1],
            loop_check: false,
        },
    )
}

#[test]
fn a_network_rate_change_never_rebuilds_an_asio_entry() {
    let d = dvs("out-3", "Dante Virtual Soundcard (x64)");
    assert_eq!(
        build_rate(&d, 96_000),
        0,
        "the driver's rate, not the network's"
    );
    let p = plan(&[ran(&d, 0)], std::slice::from_ref(&d), 44_100);
    assert_eq!(p.steps, vec![Step::Keep(0)]);
    let mut moved = d.clone();
    moved.asio.as_mut().unwrap().channels = [2, 3];
    assert_eq!(
        plan(&[ran(&d, 0)], &[moved], 96_000).stop,
        vec![0],
        "new channels rebuild it"
    );
}

#[tokio::test]
async fn an_asio_entry_is_built_and_its_worker_started_through_the_starter() {
    let started = Arc::new(std::sync::Mutex::new(Vec::<(String, &'static str)>::new()));
    let seen = started.clone();
    let start = move |sink: &OutputSink, id: &str| {
        let kind = match sink {
            OutputSink::Vban(_) => "vban",
            OutputSink::Asio(_) => "asio",
            OutputSink::Dante(..) => "dante",
        };
        seen.lock().unwrap().push((id.to_string(), kind));
    };
    let outputs = AudioOutputs::new();
    let mut resolved = HashMap::new();
    let d = dvs("out-3", "Dante Virtual Soundcard (x64)");
    apply(
        &outputs,
        settings(vec![entry("out-1", FIXED), d.clone()], 96_000),
        &mut resolved,
        &start,
    )
    .await;
    assert_eq!(
        *started.lock().unwrap(),
        vec![("out-1".to_string(), "vban"), ("out-3".to_string(), "asio")]
    );
    let list = outputs.running();
    assert!(matches!(list[1].sink, Some(OutputSink::Asio(_))));
    assert_eq!((list[1].built_rate, list[1].error.as_deref()), (0, None));
    assert!(
        !resolved.contains_key("out-3"),
        "an ASIO output resolves nothing"
    );
    // The same list again keeps it: not started twice.
    apply(
        &outputs,
        settings(vec![entry("out-1", FIXED), d], 48_000),
        &mut resolved,
        &start,
    )
    .await;
    assert_eq!(started.lock().unwrap().len(), 2);
    // Removed: its worker is told to stop at once (its queue dropped).
    let asio = match &outputs.running()[1].sink {
        Some(OutputSink::Asio(out)) => out.clone(),
        _ => panic!("no ASIO output"),
    };
    asio.push(ProgramBlock::silence(1));
    apply(&outputs, settings(vec![], 48_000), &mut resolved, &start).await;
    assert_eq!(asio.queued(), 0);
}

fn dante_output(id: &str) -> OutputEntry {
    OutputEntry::dante(
        id,
        "Dante",
        sp_core::audio_outputs::DanteDest {
            device: "SongPlayer".into(),
            ip: "10.0.0.1".into(),
            nic: None,
            latency_ms: None,
        },
    )
}

#[tokio::test]
async fn a_dante_entry_is_built_at_the_network_rate_through_the_starter() {
    let started = Arc::new(std::sync::Mutex::new(Vec::<u32>::new()));
    let seen = started.clone();
    let start = move |sink: &OutputSink, _: &str| {
        if let OutputSink::Dante(_, params, _) = sink {
            seen.lock().unwrap().push(params.network_rate);
        }
    };
    let outputs = AudioOutputs::new();
    let mut resolved = HashMap::new();
    apply(
        &outputs,
        settings(vec![dante_output("out-1")], 96_000),
        &mut resolved,
        &start,
    )
    .await;
    assert_eq!(*started.lock().unwrap(), [96_000]);
    assert_eq!(outputs.running()[0].built_rate, 96_000);
    apply(
        &outputs,
        settings(vec![dante_output("out-1")], 48_000),
        &mut resolved,
        &start,
    )
    .await;
    assert_eq!(
        *started.lock().unwrap(),
        [96_000, 48_000],
        "a new rate rebuilds it"
    );
}

#[tokio::test]
async fn a_switched_off_dante_entry_starts_nothing() {
    let started = Arc::new(std::sync::Mutex::new(0));
    let seen = started.clone();
    let start = move |_: &OutputSink, _: &str| *seen.lock().unwrap() += 1;
    let mut entry = dante_output("out-1");
    entry.enabled = false;
    let outputs = AudioOutputs::new();
    apply(
        &outputs,
        settings(vec![entry], 96_000),
        &mut HashMap::new(),
        &start,
    )
    .await;
    assert_eq!(*started.lock().unwrap(), 0);
    assert!(outputs.running()[0].sink.is_none());
}

#[path = "audio_out_task_tests_gain.rs"]
mod gain;

#[path = "audio_out_task_tests_delay.rs"]
mod delay;
