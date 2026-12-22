//! #317: the hold's thread and its settings task over a fake card; the
//! helper is a thread here (`process_tests.rs` runs it as a process).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use sp_core::gpu_clocks::{GpuClocksState, SETTING_GPU_CLOCKS_HOLD};
use tokio::sync::broadcast;

use super::fake::Fake;
use super::helper::serve;
use super::link::{Exit, Process, Started};
use super::{EXIT_WAIT, GpuClocksStore, Parts, SETTINGS_POLL, STEP_EVERY, read_switch, run};
use crate::db::models::set_setting;
use crate::exit_wait::wait_ended;

async fn settings_pool() -> sqlx::SqlitePool {
    let pool = crate::db::create_memory_pool().await.unwrap();
    crate::db::run_migrations(&pool).await.unwrap();
    pool
}

/// Polls `done` until it holds (bounded: 5 s).
async fn eventually(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting: {what}");
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
}

/// The running hold over a fake card, stepping every millisecond.
struct Rig {
    fake: Fake,
    playing: Arc<AtomicBool>,
    store: &'static GpuClocksStore,
    shutdown: broadcast::Sender<()>,
    task: tokio::task::JoinHandle<()>,
}

/// A pool where the switch is on, as on resolume-snv.
async fn switched_on() -> sqlx::SqlitePool {
    let pool = settings_pool().await;
    set_setting(&pool, SETTING_GPU_CLOCKS_HOLD, "true")
        .await
        .unwrap();
    pool
}

fn rig(pool: &sqlx::SqlitePool, playing: bool) -> Rig {
    rig_with(pool, playing, Fake::rtx(), Duration::from_secs(60))
}

/// A helper that is a thread: nothing can kill it.
struct ThreadHelper(std::thread::JoinHandle<i32>);

impl Process for ThreadHelper {
    fn exited(&mut self) -> Option<Exit> {
        self.0.is_finished().then(|| Exit {
            clean: true,
            code: "a thread's end".to_string(),
        })
    }

    fn kill(&mut self) {}
}

/// Starts the helper's own code on a thread over `fake`.
fn thread_helper(fake: &Fake) -> impl FnMut(bool) -> Result<Started, String> + Send + 'static {
    let fake = fake.clone();
    move |owed| {
        // A thread that is stuck cannot be ended: it is left.
        let stuck = || {};
        let (asked, input) = std::io::pipe().unwrap();
        let (output, answers) = std::io::pipe().unwrap();
        let open = fake.opener();
        let thread = std::thread::spawn(move || serve(asked, answers, owed, open, stuck));
        Ok(Started {
            input: Box::new(input),
            output: Box::new(output),
            process: Box::new(ThreadHelper(thread)),
        })
    }
}

/// The rig over `fake`, a step counting as hung after `hung_after`.
fn rig_with(pool: &sqlx::SqlitePool, playing: bool, fake: Fake, hung_after: Duration) -> Rig {
    let playing = Arc::new(AtomicBool::new(playing));
    let store: &'static GpuClocksStore = Box::leak(Box::default());
    let (shutdown, receiver) = broadcast::channel(1);
    let plays = playing.clone();
    let parts = Parts {
        launch: thread_helper(&fake),
        playing: move || plays.load(Ordering::Relaxed),
        store,
        step_every: Duration::from_millis(1),
        settings_every: Duration::from_millis(1),
        hung_after,
        restart_first: Duration::from_millis(1),
    };
    let task = tokio::spawn(run(pool.clone(), parts, receiver));
    Rig {
        fake,
        playing,
        store,
        shutdown,
        task,
    }
}

#[test]
fn the_cadences() {
    assert_eq!(STEP_EVERY, Duration::from_secs(1));
    assert_eq!(SETTINGS_POLL, Duration::from_secs(5));
    assert_eq!(EXIT_WAIT, Duration::from_secs(3));
}

#[tokio::test]
async fn a_play_fixes_the_clocks_and_the_shutdown_frees_them_before_the_task_ends() {
    let pool = switched_on().await;
    let rig = rig(&pool, false);
    eventually("the first step", || rig.store.current().enabled).await;
    assert_eq!(rig.store.current().state, GpuClocksState::Idle);
    assert_eq!(rig.fake.script().graphics_lock, None);

    rig.playing.store(true, Ordering::Relaxed);
    eventually("the clocks held", || {
        rig.store.current().state == GpuClocksState::Held
    })
    .await;
    let status = rig.store.current();
    assert_eq!(status.graphics_mhz, Some(1785));
    assert_eq!(status.memory_mhz, Some(9501));
    let since = status.since_ms.unwrap();
    let now = chrono::Utc::now().timestamp_millis();
    assert!((now - 60_000..=now).contains(&since), "{since} vs {now}");

    rig.shutdown.send(()).unwrap();
    assert!(wait_ended("gpu clocks", rig.task, Duration::from_secs(5)).await);
    assert_eq!(rig.fake.script().graphics_lock, None);
    assert_eq!(rig.fake.script().memory_lock, None);
    assert_eq!(rig.fake.script().open_now, 0);
    assert_eq!(rig.store.current().state, GpuClocksState::Idle);
}

#[tokio::test]
async fn the_switch_is_read_live() {
    let pool = switched_on().await;
    let rig = rig(&pool, true);
    let state = || rig.store.current().state;
    eventually("held", || state() == GpuClocksState::Held).await;
    set_setting(&pool, SETTING_GPU_CLOCKS_HOLD, "false")
        .await
        .unwrap();
    eventually("switched off", || state() == GpuClocksState::Off).await;
    assert_eq!(rig.fake.script().graphics_lock, None);
    set_setting(&pool, SETTING_GPU_CLOCKS_HOLD, "true")
        .await
        .unwrap();
    eventually("held again", || state() == GpuClocksState::Held).await;
}

/// The stored switch is read before the first step: off at the start (no
/// setting, as on a PC where nothing was measured, or `false`) never
/// touches the card.
#[tokio::test]
async fn off_at_the_start_never_touches_the_card() {
    for stored in [None, Some("false"), Some("on")] {
        let pool = settings_pool().await;
        if let Some(value) = stored {
            set_setting(&pool, SETTING_GPU_CLOCKS_HOLD, value)
                .await
                .unwrap();
        }
        let rig = rig(&pool, true);
        eventually("the first step", || rig.store.current().since_ms.is_some()).await;
        rig.shutdown.send(()).unwrap();
        assert!(wait_ended("gpu clocks", rig.task, Duration::from_secs(5)).await);
        assert_eq!(rig.store.current().state, GpuClocksState::Off, "{stored:?}");
        assert_eq!(rig.fake.script().opened, 0, "{stored:?}");
    }
}

/// A driver call that does not return: the settings task puts it on the
/// status once the step is older than the bound, and takes it off when the
/// thread steps again.
#[tokio::test]
async fn a_hung_driver_call_is_on_the_status_until_it_returns() {
    let pool = switched_on().await;
    let fake = Fake::rtx();
    fake.hold_locks(true);
    let rig = rig_with(&pool, true, fake, Duration::from_millis(100));
    let error = || rig.store.current().error.unwrap_or_default();
    eventually("the hung call shown", || {
        error().contains("has not returned")
    })
    .await;
    assert_eq!(rig.fake.script().graphics_lock, None, "still in the call");
    rig.fake.hold_locks(false);
    eventually("held once it returns", || {
        let status = rig.store.current();
        status.state == GpuClocksState::Held && status.error.is_none()
    })
    .await;
    rig.shutdown.send(()).unwrap();
    assert!(wait_ended("gpu clocks", rig.task, Duration::from_secs(5)).await);
}

#[tokio::test]
async fn a_switch_that_cannot_be_read_stays_as_it_was() {
    let pool = settings_pool().await;
    assert!(!read_switch(&pool, true).await, "unset = off");
    set_setting(&pool, SETTING_GPU_CLOCKS_HOLD, " true\n")
        .await
        .unwrap();
    assert!(read_switch(&pool, false).await, "true = on");
    sqlx::query("DROP TABLE settings")
        .execute(&pool)
        .await
        .unwrap();
    assert!(read_switch(&pool, true).await);
    assert!(!read_switch(&pool, false).await);
}

/// #405: the rig-service status names a stuck driver call by itself.
#[test]
fn a_stuck_driver_call_is_told_until_it_ends() {
    let store = GpuClocksStore::default();
    assert_eq!(store.hung(), None);
    store.set_hung(Some("a call hangs".to_string()));
    assert_eq!(store.hung().as_deref(), Some("a call hangs"));
    store.set_hung(None);
    assert_eq!(store.hung(), None);
}
