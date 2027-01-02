//! #233: the outputs' settings task. Every [`OUTPUTS_SETTINGS_POLL`] it makes
//! one pass ([`tick`]): the one-time `vban_*` migration (`audio_out_migrate.rs`)
//! until it has run — a failed one is tried again on the next pass — then
//! the list (read leniently) and the network rate, applied: an entry
//! identical to a running one up to its name (and built for the same rate)
//! is KEPT — its thread, queue and frame counter run on, a new name only
//! relabels it; unless its thread could not start
//! (`RunningOutput::start_failed`): that one is rebuilt on every pass until
//! it starts — a new or changed one is built (its target resolved, its
//! thread started), a removed or changed one is discarded
//! (`OutputSink::discard`: its queue dropped, no push taken after it, its
//! thread exits after at most the block it already holds; only the
//! shutdown's `stop_all` drains). A stored value that is no list changes nothing (Review Focus
//! 3): what runs keeps running and the problem is named. A kept VBAN output
//! re-resolves its target every `VBAN_RESOLVE_EVERY`; a failed re-resolve
//! keeps the last good address. The thread starter is a parameter, so a unit
//! test on the Windows job starts no real thread. An ASIO entry (#233 lane 3)
//! follows its driver's rate (`build_rate` 0: a network-rate change never
//! rebuilds it), resolves nothing, and starts it through the same starter
//! (its worker runs in the ASIO host process, `audio_host`); a running
//! driver off the network's rate or with a buffer over a third of a grid
//! slot is WARNed once (`OutputStatus::note`).
//!
//! #289 step 4: the pass also moves the stored list to delays from the stamp,
//! once (`audio_out_seed.rs`). An ASIO / Dante output that found its old
//! entry's delay from the stamp has it written into the list, and the entry
//! that then reads so is the one it plays ([`plays_as`]): KEPT.
//!
//! #403: an entry whose only change is its name OR its gain is KEPT (a
//! rebuild would be a gap: a VBAN counter jump, an ASIO / Dante reopen): the
//! fan-out's gain stage ramps to the new gain (`audio_out.rs`), one INFO per
//! change. The pass also reads `program_ndi_gain_db` and asks NDI's audio
//! for it (one INFO per change; a failed read changes nothing).

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use sp_core::audio_outputs::{OutputEntry, OutputType, effective_rate};
use sqlx::SqlitePool;
use tokio::sync::broadcast;
use tracing::{info, warn};

use crate::playback::asio_out::{AsioOut, run_asio_worker};
use crate::playback::audio_out::{AudioOutputs, OutputSink, OutputStatus, RunningOutput};
use crate::playback::audio_out_config::{OutputsSettings, load, load_ndi_gain_db};
use crate::playback::audio_out_migrate::{MigrationOutcome, migrate_vban_settings};
use crate::playback::audio_out_seed::{seed_outputs, settle};
use crate::playback::dante_device::{DanteDevice, DanteLink, DanteParams};
use crate::playback::vban_out::{VbanConfig, VbanOut, needs_resolve, resolve_dest};

/// How often the list is re-read (#210's VBAN settings poll).
pub const OUTPUTS_SETTINGS_POLL: Duration = Duration::from_secs(5);

/// Starts a built output's thread: [`start_output_thread`] in production, a
/// recorder in the tests.
pub type StartThread = dyn Fn(&OutputSink, &str) + Send + Sync;

/// What to do with one wanted entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Keep the running output at this index.
    Keep(usize),
    Build,
}

/// One step per wanted entry (settings order), and the running outputs to stop.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub steps: Vec<Step>,
    pub stop: Vec<usize>,
}

/// The rate an entry's output is built for. An ASIO output follows its
/// driver's rate (`0`), so a network-rate change never rebuilds it.
pub fn build_rate(entry: &OutputEntry, network_rate: u32) -> u32 {
    match entry.kind {
        OutputType::Vban | OutputType::Dante => effective_rate(entry.rate, network_rate),
        OutputType::Asio => 0,
    }
}

/// Whether a running output's entry is the wanted one up to its name and
/// its gain: a new name only relabels the output, a new gain (#403) only
/// ramps its level; its thread runs on.
pub fn same_but_name_or_gain(running: &OutputEntry, wanted: &OutputEntry) -> bool {
    let relabelled = OutputEntry {
        name: wanted.name.clone(),
        gain_db: wanted.gain_db,
        ..running.clone()
    };
    relabelled == *wanted
}

/// The entry a running output plays now: its own, or, once its delay settled
/// (`asio_out_delay.rs`), the same with that delay from the stamp.
/// An entry that counts from the stamp already gives its own delay back.
pub fn plays_as(output: &RunningOutput) -> OutputEntry {
    let settled = match &output.sink {
        Some(OutputSink::Asio(out) | OutputSink::Dante(out, ..)) => out.delay().stamp_ms(),
        _ => None,
    };
    match settled {
        Some(ms) => OutputEntry {
            delay_ms: ms,
            hand_off_delay: false,
            ..output.entry.clone()
        },
        _ => output.entry.clone(),
    }
}

/// Keep, build, stop. Ids are unique (validated), so at most one running
/// output matches a wanted entry. An output whose thread could not start is
/// never kept: it is rebuilt (retried) on every pass until it starts.
pub fn plan(running: &[RunningOutput], wanted: &[OutputEntry], network_rate: u32) -> Plan {
    let mut kept = vec![false; running.len()];
    let mut steps = Vec::with_capacity(wanted.len());
    for w in wanted {
        let rate = build_rate(w, network_rate);
        let same = (0..running.len()).find(|&i| {
            (same_but_name_or_gain(&running[i].entry, w)
                || same_but_name_or_gain(&plays_as(&running[i]), w))
                && running[i].built_rate == rate
                && !running[i].start_failed()
        });
        match same {
            Some(i) => {
                kept[i] = true;
                steps.push(Step::Keep(i));
            }
            None => steps.push(Step::Build),
        }
    }
    let stop = (0..running.len()).filter(|&i| !kept[i]).collect();
    Plan { steps, stop }
}

/// Apply one read of the settings (see the module doc).
pub async fn apply(
    outputs: &AudioOutputs,
    settings: OutputsSettings,
    resolved: &mut HashMap<String, Instant>,
    start: &StartThread,
) {
    if settings.not_a_list {
        outputs.set_problems(settings.problems);
        return;
    }
    let running = outputs.running();
    let plan = plan(&running, &settings.entries, settings.network_rate);
    for &i in &plan.stop {
        resolved.remove(&running[i].entry.id);
    }
    let mut next = Vec::with_capacity(settings.entries.len());
    for (entry, step) in settings.entries.iter().zip(&plan.steps) {
        let output = match *step {
            Step::Keep(i) => {
                log_gain(&running[i].entry, entry.gain_db);
                let mut kept = running[i].clone();
                kept.entry = entry.clone();
                refresh_vban(&kept, resolved).await;
                kept
            }
            Step::Build => build(entry, settings.network_rate, resolved, start).await,
        };
        next.push(output);
    }
    outputs.replace(next);
    for &i in &plan.stop {
        if let Some(sink) = &running[i].sink {
            sink.discard();
        }
        log_stopped(&running[i].entry);
    }
    outputs.set_network_rate(settings.network_rate);
    outputs.set_problems(settings.problems);
}

/// An entry's output: disabled = listed with no sink; a VBAN entry gets its
/// output resolved and its thread started; a build error is kept on it.
async fn build(
    entry: &OutputEntry,
    network_rate: u32,
    resolved: &mut HashMap<String, Instant>,
    start: &StartThread,
) -> RunningOutput {
    let built_rate = build_rate(entry, network_rate);
    let mut output = RunningOutput {
        entry: entry.clone(),
        built_rate,
        sink: None,
        error: None,
    };
    if !entry.enabled {
        return output;
    }
    match entry.kind {
        OutputType::Vban => match (VbanOut::for_entry(entry, network_rate), entry.vban.clone()) {
            (Ok(out), Some(dest)) => {
                let out = Arc::new(out);
                out.set_config(resolve_dest(dest, true, Vec::new()).await);
                resolved.insert(entry.id.clone(), Instant::now());
                warn_unresolved(&entry.id, &out.config());
                let sink = OutputSink::Vban(out);
                start(&sink, &entry.id);
                log_started(entry, built_rate);
                output.sink = Some(sink);
            }
            (Err(e), _) => output.error = Some(e),
            (Ok(_), None) => output.error = Some("not a VBAN entry".into()),
        },
        OutputType::Asio => match AsioOut::for_entry(entry) {
            Ok(out) => {
                // #229: an open at another rate proves the card's first.
                let out = out.with_network_rate(network_rate);
                let sink = OutputSink::Asio(Arc::new(out));
                start(&sink, &entry.id);
                log_started(entry, built_rate);
                output.sink = Some(sink);
            }
            Err(e) => output.error = Some(e),
        },
        OutputType::Dante => match (
            AsioOut::for_dante(entry),
            DanteParams::for_entry(entry, network_rate),
        ) {
            (Ok(out), Ok(params)) => {
                let sink = OutputSink::Dante(Arc::new(out), params, DanteLink::default());
                start(&sink, &entry.id);
                log_started(entry, built_rate);
                output.sink = Some(sink);
            }
            (Err(e), _) | (_, Err(e)) => output.error = Some(e),
        },
    }
    output
}

/// A kept VBAN output's DNS, on #210's cadence (`needs_resolve`).
async fn refresh_vban(output: &RunningOutput, resolved: &mut HashMap<String, Instant>) {
    let (Some(OutputSink::Vban(out)), Some(dest)) = (&output.sink, output.entry.vban.clone())
    else {
        return;
    };
    let since = resolved.get(&output.entry.id).map(Instant::elapsed);
    if !needs_resolve(false, true, since) {
        return;
    }
    let cfg = resolve_dest(dest, true, out.config().targets.clone()).await;
    warn_unresolved(&output.entry.id, &cfg);
    out.set_config(cfg);
    resolved.insert(output.entry.id.clone(), Instant::now());
}

/// What the task carries from one pass to the next.
#[derive(Debug, Default)]
pub struct TaskState {
    resolved: HashMap<String, Instant>,
    reported: Vec<String>,
    /// #233: the outputs' notes already WARNed (`id: note`).
    noted: Vec<String>,
    migrated: bool,
    /// #289 step 4: the list counts from the stamp.
    seeded: bool,
}

/// One pass of the task: the migration until it has run, then the list read
/// and applied. A pass that cannot read the settings changes nothing.
pub async fn tick(
    pool: &SqlitePool,
    outputs: &AudioOutputs,
    state: &mut TaskState,
    start: &StartThread,
) {
    if !state.migrated {
        match migrate_vban_settings(pool).await {
            Ok(outcome) => {
                log_migration(&outcome);
                state.migrated = true;
            }
            Err(e) => warn!(
                %e,
                "audio outputs: the vban_* migration failed — tried again on the next pass"
            ),
        }
    }
    // After #210's keys became a list: that one counts the old way too.
    if state.migrated && !state.seeded {
        match seed_outputs(pool).await {
            Ok(moved) => {
                log_seeded(moved.as_ref());
                state.seeded = true;
            }
            Err(e) => warn!(
                %e,
                "audio outputs: moving the delays to the stamp failed — they are converted as read, tried again on the next pass"
            ),
        }
    }
    match load_ndi_gain_db(pool).await {
        Ok(db) => {
            let was = outputs.ndi_gain_db();
            if outputs.set_ndi_gain_db(db) {
                log_ndi_gain(was, db);
            }
        }
        Err(e) => warn!(%e, "audio outputs: reading program_ndi_gain_db failed"),
    }
    match load(pool).await {
        Ok(settings) => {
            warn_new_problems(&settings.problems, &state.reported);
            state.reported = settings.problems.clone();
            apply(outputs, settings, &mut state.resolved, start).await;
            settle_outputs(pool, outputs).await;
            warn_new_notes(&outputs.status(), &mut state.noted);
        }
        Err(e) => warn!(%e, "audio outputs: reading the settings failed"),
    }
}

/// #289 step 4: write the delay each running output found for an old entry.
async fn settle_outputs(pool: &SqlitePool, outputs: &AudioOutputs) {
    for output in outputs.running().iter() {
        let now = plays_as(output);
        if !output.entry.hand_off_delay || now.hand_off_delay {
            continue;
        }
        match settle(pool, &output.entry, now.delay_ms).await {
            Ok(written) => log_settled(&output.entry, now.delay_ms, written),
            Err(e) => warn!(
                %e,
                id = %output.entry.id,
                "audio output: writing the delay from the stamp failed — tried again on the next pass"
            ),
        }
    }
}

/// The production starter: a VBAN output's paced thread, an ASIO output's
/// worker.
pub fn start_output_thread(sink: &OutputSink, id: &str) {
    match sink {
        OutputSink::Vban(out) => start_vban_thread(out, id),
        OutputSink::Asio(out) => start_asio_thread(out, id),
        OutputSink::Dante(out, params, link) => {
            start_dante_thread(out, id, params.clone(), link.clone());
        }
    }
}

/// #285: a Dante output's worker, in this process on every platform (the
/// stack loads no driver, so the spawn finding does not reach it).
#[cfg_attr(test, mutants::skip)] // OS thread spawn
pub fn start_dante_thread(out: &Arc<AsioOut>, id: &str, params: DanteParams, link: DanteLink) {
    let worker = Arc::clone(out);
    let name = format!("dante-{id}");
    #[cfg(windows)]
    let thread = name.clone();
    let spawned = std::thread::Builder::new().name(name).spawn(move || {
        // #448: it fills the Dante output's blocks, so nothing ordinary
        // may hold it.
        #[cfg(windows)]
        let _mmcss = crate::playback::mmcss::join_pro_audio(&thread);
        let wall = crate::playback::wallclock::WallClock::system();
        let mut clock = crate::playback::vban_out::WallVbanClock::new(wall);
        run_asio_worker(&worker, &mut DanteDevice::linked(params, link), &mut clock);
    });
    if let Err(e) = spawned {
        out.set_start_error(format!("the output's thread did not start: {e}"));
    }
}

/// #233: an ASIO output on Windows runs in the ASIO host process
/// (`audio_host`: SongPlayer spawns children, and a child spawned from the
/// process that holds a SoundGrid driver resyncs it), fed by its forwarder
/// thread; elsewhere it never opens and says why.
pub fn start_asio_thread(out: &Arc<AsioOut>, id: &str) {
    #[cfg(windows)]
    crate::audio_host::client_win::start_remote(out.clone(), id.to_string());
    #[cfg(not(windows))]
    {
        let _ = id;
        out.set_windows_only();
    }
}

/// Windows: the output's paced thread (#210's, MMCSS "Pro Audio").
#[cfg_attr(test, mutants::skip)] // OS thread spawn; Windows-only, like #210's
pub fn start_vban_thread(out: &Arc<VbanOut>, id: &str) {
    #[cfg(windows)]
    crate::playback::vban_out::spawn_vban_thread(out.clone(), id.to_string());
    #[cfg(not(windows))]
    let _ = (out, id);
}

#[cfg_attr(test, mutants::skip)] // logging only
fn warn_unresolved(id: &str, cfg: &VbanConfig) {
    for t in cfg.targets.iter().filter(|t| t.error.is_some()) {
        warn!(
            id,
            spec = %t.spec,
            error = t.error.as_deref().unwrap_or_default(),
            kept = ?t.addr,
            "audio output: resolving a VBAN target failed"
        );
    }
}

#[cfg_attr(test, mutants::skip)] // logging only; the notes are tested through `OutputStatus::note`
fn warn_new_notes(status: &[OutputStatus], noted: &mut Vec<String>) {
    let now: Vec<String> = status
        .iter()
        .filter_map(|s| s.note.as_ref().map(|n| format!("{}: {n}", s.id)))
        .collect();
    for n in now.iter().filter(|n| !noted.contains(n)) {
        warn!(
            note = %n,
            "audio output: it runs, but not as set (another rate than the network's, a long buffer, a delay it cannot play)"
        );
    }
    *noted = now;
}

#[cfg_attr(test, mutants::skip)] // logging only; the problems are tested through `outputs_problems`
fn warn_new_problems(problems: &[String], reported: &[String]) {
    for p in problems.iter().filter(|p| !reported.contains(p)) {
        warn!(problem = %p, "audio outputs: a stored entry is skipped");
    }
}

#[cfg_attr(test, mutants::skip)] // logging only
fn log_seeded(moved: Option<&(String, String)>) {
    if let Some((before, after)) = moved {
        info!(
            %before,
            %after,
            "audio outputs: the delays count from the stamp now, each output at its old instant (stored in audio_outputs_stamp; audio_outputs stays as older versions read it)"
        );
    }
}

#[cfg_attr(test, mutants::skip)] // logging only
fn log_settled(entry: &OutputEntry, delay_ms: f64, written: bool) {
    info!(
        id = %entry.id,
        name = %entry.name,
        before_ms = entry.delay_ms,
        delay_ms,
        written,
        "audio output: the device is known, its delay counts from the stamp (the same instant)"
    );
}

#[cfg_attr(test, mutants::skip)] // logging only
fn log_gain(running: &OutputEntry, gain_db: f64) {
    if running.gain_db != gain_db {
        info!(
            id = %running.id,
            name = %running.name,
            from_db = running.gain_db,
            to_db = gain_db,
            "audio output: gain changed — it ramps there over 50 ms, the output runs on"
        );
    }
}

#[cfg_attr(test, mutants::skip)] // logging only; the change is set_ndi_gain_db's (tested)
fn log_ndi_gain(from_db: f64, to_db: f64) {
    info!(
        from_db,
        to_db,
        "program NDI audio: gain changed — the first read is taken at once, a later change ramps over 50 ms"
    );
}

#[cfg_attr(test, mutants::skip)] // logging only
fn log_started(entry: &OutputEntry, rate: u32) {
    info!(
        id = %entry.id,
        name = %entry.name,
        kind = entry.kind.as_str(),
        rate,
        delay_ms = entry.delay_ms,
        gain_db = entry.gain_db,
        "audio output: started"
    );
}

#[cfg_attr(test, mutants::skip)] // logging only
fn log_stopped(entry: &OutputEntry) {
    info!(id = %entry.id, name = %entry.name, "audio output: stopped");
}

#[cfg_attr(test, mutants::skip)] // logging only; the decision is migrate_vban_settings' (tested)
fn log_migration(outcome: &MigrationOutcome) {
    match outcome {
        MigrationOutcome::Nothing => {}
        MigrationOutcome::Migrated(m) => {
            let ids: Vec<&str> = m.entries.iter().map(|e| e.id.as_str()).collect();
            info!(
                ?ids,
                "audio outputs: #210's VBAN settings became entries (48 kHz INT24, unchanged; \
                 the vban_* keys stay for a rollback)"
            );
            for s in &m.skipped {
                warn!(spec = %s, "audio outputs: a #210 VBAN target was not migrated");
            }
        }
    }
}

/// Spawn [`run_outputs_task`] with the real thread starter.
#[cfg_attr(test, mutants::skip)] // task spawn
pub fn start_outputs(
    pool: SqlitePool,
    outputs: Arc<AudioOutputs>,
    shutdown: &broadcast::Sender<()>,
) {
    let start: Arc<StartThread> = Arc::new(start_output_thread);
    tokio::spawn(run_outputs_task(pool, outputs, shutdown.subscribe(), start));
}

/// The task: a [`tick`] every 5 s until shutdown, then stop every output.
#[cfg_attr(test, mutants::skip)] // a timer loop around tick (tested)
pub async fn run_outputs_task(
    pool: SqlitePool,
    outputs: Arc<AudioOutputs>,
    mut shutdown: broadcast::Receiver<()>,
    start: Arc<StartThread>,
) {
    let mut state = TaskState::default();
    loop {
        tick(&pool, &outputs, &mut state, start.as_ref()).await;
        tokio::select! {
            _ = shutdown.recv() => break,
            _ = tokio::time::sleep(OUTPUTS_SETTINGS_POLL) => {}
        }
    }
    outputs.stop_all();
    info!("audio outputs: settings task stopped");
}

#[cfg(test)]
#[path = "audio_out_task_tests.rs"]
mod tests;
