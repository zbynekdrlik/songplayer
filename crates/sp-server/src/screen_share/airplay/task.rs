//! #364: the AirPlay receiver's task — once a second it reads the settings,
//! starts the loopback receiver at the first switch-on, installs the UxPlay
//! bundle, keeps UxPlay to the settings ([`Supervisor`]) and publishes
//! `share.airplay`. A switched-on receiver with no PIN gets one made and
//! stored (four random digits).

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sp_core::screen_share_airplay::{self as cfg, AirplayStatus};
use sqlx::SqlitePool;
use tokio::sync::broadcast;
use tracing::{info, warn};

use super::child::{Bundle, UXPLAY};
use super::receiver::ReceiverState;
use crate::screen_share::ShareShared;
use crate::screen_share::phone::feed::{Feed, FeedCounts};
use crate::screen_share::phone::h264_depay::DepayCounts;
use crate::screen_share::phone::kind::AIRPLAY;
use crate::screen_share::supervisor::{ChildStatus, Launcher, Running, Supervisor, Wanted};

/// What the settings ask for now, the PIN empty while none is stored.
pub async fn read_stored(pool: &SqlitePool) -> Result<Wanted, sqlx::Error> {
    use crate::db::models::get_setting;
    let get = |k| get_setting(pool, k);
    let enabled = cfg::enabled(get(cfg::SETTING_AIRPLAY_ENABLED).await?.as_deref());
    let name = cfg::name(
        get(cfg::SETTING_AIRPLAY_NAME).await?.as_deref(),
        get(sp_core::config::SETTING_NODE_NAME).await?.as_deref(),
    );
    let pin = cfg::pin(get(cfg::SETTING_AIRPLAY_PIN).await?.as_deref()).unwrap_or_default();
    Ok(Wanted { enabled, name, pin })
}

/// [`read_stored`]; a switched-on receiver with no valid PIN gets
/// `fresh_pin` stored. Only this task makes one: two makers would race.
pub async fn read_wanted(
    pool: &SqlitePool,
    fresh_pin: impl FnOnce() -> String,
) -> Result<Wanted, sqlx::Error> {
    use crate::db::models::set_setting;
    let mut wanted = read_stored(pool).await?;
    if wanted.enabled && wanted.pin.is_empty() {
        wanted.pin = fresh_pin();
        match set_setting(pool, cfg::SETTING_AIRPLAY_PIN, &wanted.pin).await {
            Ok(()) => info!("airplay: a PIN was made and stored"),
            Err(e) => warn!(%e, "airplay: storing the made PIN failed"),
        }
    }
    Ok(wanted)
}

/// `share.airplay` from its parts.
pub fn status_of(
    wanted: &Wanted,
    child: &ChildStatus,
    feed: &FeedCounts,
    depay: &DepayCounts,
) -> AirplayStatus {
    AirplayStatus {
        enabled: wanted.enabled,
        state: child.state.to_string(),
        reason: child.reason.clone(),
        name: wanted.name.clone(),
        pin: (!wanted.pin.is_empty()).then(|| wanted.pin.clone()),
        pid: child.pid,
        starts: child.starts,
        exits: child.exits,
        video_packets: feed.video_packets,
        audio_packets: feed.audio_packets,
        bad_packets: feed.bad_packets,
        units: depay.units,
        broken_units: depay.broken,
        lost_packets: depay.lost,
        filled_frames: feed.filled_frames,
        stale_frames: feed.stale_frames,
        relays: feed.relays,
        refused: feed.refused,
        new_streams: feed.new_streams,
        video_restarts: depay.restarts,
    }
}

/// A launcher that refuses with `why` (the bundle is not there yet).
pub struct Refusing(pub String);

impl Launcher for Refusing {
    fn launch(&mut self, _args: &[String]) -> Result<Box<dyn Running>, String> {
        Err(self.0.clone())
    }
}

/// The task (module doc). `make_launcher` builds the real launcher once the
/// bundle is installed (`None` off Windows).
#[cfg_attr(test, mutants::skip)]
pub fn spawn(
    pool: SqlitePool,
    shared: Arc<ShareShared>,
    tools_dir: std::path::PathBuf,
    mut shutdown: broadcast::Receiver<()>,
) {
    tokio::spawn(async move {
        // Set by UxPlay's output while a phone mirrors.
        let mirrors = Arc::new(AtomicBool::new(false));
        let mut feed = Feed::new(shared.clone(), AIRPLAY);
        feed.hold_while(mirrors.clone());
        let feed = Arc::new(Mutex::new(feed));
        let state = Arc::new(ReceiverState::default());
        let mut receiving = false;
        let mut supervisor = Supervisor::new(UXPLAY);
        let mut launcher: Option<Box<dyn Launcher>> = None;
        // The bundle is installed on a task of its own: a slow download
        // never holds this loop (the switch, the status, the shutdown).
        let mut bundle_job: Option<tokio::task::JoinHandle<Result<Bundle, String>>> = None;
        let mut bind_error: Option<String> = None;
        let mut bundle_error: Option<String> = None;
        let mut next_bundle_try = 0i64;
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        loop {
            tokio::select! {
                _ = tick.tick() => {}
                _ = shutdown.recv() => break,
            }
            // a read that failed changes nothing: UxPlay runs on as it is
            let wanted = match read_wanted(&pool, || cfg::pin_from(rand::random())).await {
                Ok(w) => w,
                Err(e) => {
                    warn!(%e, "airplay: the settings could not be read, the last ones stand");
                    continue;
                }
            };
            let now = crate::playback::fleet_shift::timeline_now_100ns();
            if wanted.enabled && !receiving {
                match super::receiver::start(feed.clone(), state.clone(), now_us) {
                    Ok(()) => {
                        receiving = true;
                        bind_error = None;
                    }
                    Err(e) => {
                        bind_error =
                            Some(format!("the RTP ports 5600 / 5602 could not be bound: {e}"))
                    }
                }
            }
            if wanted.enabled
                && launcher.is_none()
                && bundle_job.is_none()
                && now >= next_bundle_try
            {
                let dir = tools_dir.clone();
                bundle_job = Some(tokio::spawn(
                    async move { super::bundle::ensure(&dir).await },
                ));
            }
            if let Some(job) = bundle_job.take_if(|j| j.is_finished()) {
                match job
                    .await
                    .unwrap_or_else(|e| Err(format!("the install task failed: {e}")))
                {
                    Ok(bundle) => {
                        launcher = super::child_launcher(bundle, &tools_dir, mirrors.clone());
                        bundle_error = launcher
                            .is_none()
                            .then(|| "AirPlay runs on Windows only".to_string());
                    }
                    Err(e) => {
                        warn!(%e, "airplay: the UxPlay bundle is not installed");
                        bundle_error = Some(e);
                        next_bundle_try = now + 600_000_000;
                    }
                }
            }
            let mut refusing = Refusing(
                bind_error
                    .clone()
                    .or_else(|| bundle_error.clone())
                    .unwrap_or_else(|| "the UxPlay bundle is being installed".into()),
            );
            let l: &mut dyn Launcher = match launcher.as_mut() {
                Some(l) if receiving => l.as_mut(),
                _ => &mut refusing,
            };
            supervisor.step(&wanted, now, l);
            let (fc, dc) = {
                let f = feed.lock().unwrap_or_else(|p| p.into_inner());
                (f.counts, f.depay_counts())
            };
            shared.set_airplay(status_of(&wanted, &supervisor.status, &fc, &dc));
        }
        supervisor.stop();
        state.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        info!("airplay: stopped");
    });
}

#[cfg_attr(test, mutants::skip)]
fn now_us() -> i64 {
    crate::playback::fleet_shift::timeline_now_100ns() / 10
}

#[cfg(test)]
#[path = "task_tests.rs"]
mod tests;
