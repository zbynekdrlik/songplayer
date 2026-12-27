//! #364: UxPlay's command line, environment and supervisor.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use super::*;

const S: i64 = 10_000_000;

#[derive(Default)]
struct Log {
    launches: Vec<Vec<String>>,
    stops: u32,
    exit: Option<String>,
    refuse: Option<String>,
}

struct FakeChild(Arc<Mutex<Log>>, u32);

impl Running for FakeChild {
    fn exited(&mut self) -> Option<String> {
        self.0.lock().unwrap().exit.take()
    }
    fn stop(&mut self) {
        self.0.lock().unwrap().stops += 1;
    }
    fn pid(&self) -> u32 {
        self.1
    }
}

struct FakeLauncher(Arc<Mutex<Log>>);

impl Launcher for FakeLauncher {
    fn launch(&mut self, args: &[String]) -> Result<Box<dyn Running>, String> {
        let mut log = self.0.lock().unwrap();
        if let Some(why) = log.refuse.clone() {
            return Err(why);
        }
        log.launches.push(args.to_vec());
        let pid = 100 + log.launches.len() as u32;
        Ok(Box::new(FakeChild(self.0.clone(), pid)))
    }
}

fn rig() -> (Arc<Mutex<Log>>, FakeLauncher, Supervisor) {
    let log = Arc::new(Mutex::new(Log::default()));
    (log.clone(), FakeLauncher(log), Supervisor::default())
}

fn on(name: &str, pin: &str) -> Wanted {
    Wanted {
        enabled: true,
        name: name.into(),
        pin: pin.into(),
    }
}

#[test]
fn the_command_line_forwards_both_streams_to_the_receivers_ports() {
    let a = uxplay_args("Sála", "0420");
    assert_eq!(
        a,
        [
            "-n",
            "Sála",
            "-nh",
            "-pin",
            "0420",
            "-p",
            "-vrtp",
            "config-interval=1 timestamp-offset=0 perfect-rtptime=false ! udpsink host=127.0.0.1 port=5600 sync=false",
            "-artp",
            "pt=96 timestamp-offset=0 perfect-rtptime=false ! udpsink host=127.0.0.1 port=5602 sync=false",
        ]
    );
}

/// #364 round 8: the bundle's build check (`rtp_pts_check`) and its smoke
/// run UxPlay's forwarding with the pipelines SongPlayer gives it.
#[test]
fn the_bundle_scripts_forward_with_the_same_pipelines() {
    let a = uxplay_args("x", "0000");
    let build = include_str!("../../../../../scripts/uxplay/build-bundle.sh");
    let smoke = include_str!("../../../../../scripts/uxplay/smoke.ps1");
    for (flag, pipeline) in [(&a[6], &a[7]), (&a[8], &a[9])] {
        assert!(flag.starts_with('-'), "{flag}");
        assert!(
            build.contains(pipeline.as_str()),
            "build-bundle.sh: {pipeline}"
        );
        assert!(smoke.contains(pipeline.as_str()), "smoke.ps1: {pipeline}");
    }
}

#[test]
fn the_environment_loads_gstreamer_from_the_bundle_only() {
    let b = Bundle {
        root: PathBuf::from("/t/uxplay"),
    };
    assert_eq!(b.exe(), Path::new("/t/uxplay/bin/uxplay.exe"));
    let sys = std::env::join_paths([PathBuf::from("/sys/a"), PathBuf::from("/sys/b")]).unwrap();
    let env = uxplay_env(&b, Some(sys), Path::new("/data/reg.bin"));
    let get = |k: &str| {
        env.iter()
            .find(|(n, _)| *n == k)
            .map(|(_, v)| v.clone())
            .unwrap()
    };
    let path: Vec<PathBuf> = std::env::split_paths(&get("PATH")).collect();
    assert_eq!(path[0], PathBuf::from("/t/uxplay/bin"));
    assert_eq!(
        path[1..],
        [PathBuf::from("/sys/a"), PathBuf::from("/sys/b")]
    );
    // compared as paths, component by component: the code joins with `\\`
    // on Windows (CI run 49835285560), and a path's `/` is a separator there
    assert_eq!(
        Path::new(&get("GST_PLUGIN_SYSTEM_PATH")),
        Path::new("/t/uxplay/lib/gstreamer-1.0")
    );
    assert_eq!(get("GST_PLUGIN_PATH"), OsString::new());
    assert_eq!(
        Path::new(&get("GST_PLUGIN_SCANNER")),
        Path::new("/t/uxplay/libexec/gstreamer-1.0/gst-plugin-scanner.exe")
    );
    assert_eq!(get("GST_REGISTRY"), OsString::from("/data/reg.bin"));
    let bare = uxplay_env(&b, None, Path::new("/r"));
    assert_eq!(Path::new(&bare[0].1), Path::new("/t/uxplay/bin"));
}

#[test]
fn off_starts_nothing_and_on_starts_it_once() {
    let (log, mut l, mut s) = rig();
    let off = Wanted {
        enabled: false,
        ..on("SongPlayer", "1234")
    };
    s.step(&off, 0, &mut l);
    assert_eq!(s.status.state, "off");
    assert!(log.lock().unwrap().launches.is_empty());
    s.step(&on("SongPlayer", "1234"), S, &mut l);
    s.step(&on("SongPlayer", "1234"), 2 * S, &mut l);
    assert_eq!(log.lock().unwrap().launches.len(), 1);
    assert_eq!(s.status.state, "running");
    assert_eq!(s.status.pid, Some(101));
    assert_eq!(s.status.starts, 1);
}

#[test]
fn a_changed_name_or_pin_restarts_it_once_the_killed_one_exited() {
    let (log, mut l, mut s) = rig();
    s.step(&on("A", "1111"), 0, &mut l);
    s.step(&on("B", "1111"), S, &mut l);
    assert_eq!(log.lock().unwrap().stops, 1);
    assert_eq!(s.status.state, "waiting");
    assert_eq!(s.status.reason, None);
    s.step(&on("B", "1111"), 3 * S, &mut l);
    assert_eq!(
        log.lock().unwrap().launches.len(),
        1,
        "the killed UxPlay has not exited: it may still hold its ports"
    );
    log.lock().unwrap().exit = Some("killed".into());
    s.step(&on("B", "1111"), 3 * S + 1, &mut l);
    assert_eq!(log.lock().unwrap().launches.len(), 2);
    s.step(&on("B", "2222"), 4 * S, &mut l);
    log.lock().unwrap().exit = Some("killed".into());
    s.step(&on("B", "2222"), 4 * S + 1, &mut l);
    let log = log.lock().unwrap();
    assert_eq!(log.stops, 2);
    assert_eq!(log.launches.len(), 3);
    assert_eq!(log.launches[1][1], "B");
    assert_eq!(log.launches[2][4], "2222");
}

#[test]
fn switching_it_off_stops_it() {
    let (log, mut l, mut s) = rig();
    s.step(&on("A", "1111"), 0, &mut l);
    let off = Wanted {
        enabled: false,
        ..on("A", "1111")
    };
    s.step(&off, S, &mut l);
    assert_eq!(log.lock().unwrap().stops, 1);
    assert_eq!(s.status.state, "off");
    assert_eq!(s.status.pid, None);
}

#[test]
fn an_exit_waits_the_backoff_and_a_long_run_resets_it() {
    let (log, mut l, mut s) = rig();
    let w = on("A", "1111");
    s.step(&w, 0, &mut l);
    log.lock().unwrap().exit = Some("code 1".into());
    s.step(&w, S, &mut l);
    assert_eq!(s.status.state, "waiting");
    assert_eq!(s.status.exits, 1);
    assert_eq!(s.status.reason.as_deref(), Some("UxPlay exited: code 1"));
    s.step(&w, 2 * S, &mut l);
    assert_eq!(
        log.lock().unwrap().launches.len(),
        1,
        "not before 2 s after the exit"
    );
    s.step(&w, 3 * S, &mut l);
    assert_eq!(log.lock().unwrap().launches.len(), 2);
    // a second quick exit waits 10 s
    log.lock().unwrap().exit = Some("code 1".into());
    s.step(&w, 4 * S, &mut l);
    s.step(&w, 13 * S, &mut l);
    assert_eq!(log.lock().unwrap().launches.len(), 2);
    s.step(&w, 14 * S, &mut l);
    assert_eq!(log.lock().unwrap().launches.len(), 3);
    // a run of a minute resets it to 2 s
    log.lock().unwrap().exit = Some("code 1".into());
    s.step(&w, 74 * S, &mut l);
    s.step(&w, 76 * S, &mut l);
    assert_eq!(log.lock().unwrap().launches.len(), 4);
}

#[test]
fn a_refused_start_names_why_and_waits_the_backoff() {
    let (log, mut l, mut s) = rig();
    log.lock().unwrap().refuse = Some("the bundle is not ready".into());
    let w = on("A", "1111");
    s.step(&w, 0, &mut l);
    assert_eq!(s.status.state, "waiting");
    assert_eq!(s.status.reason.as_deref(), Some("the bundle is not ready"));
    log.lock().unwrap().refuse = None;
    s.step(&w, S, &mut l);
    assert!(log.lock().unwrap().launches.is_empty());
    s.step(&w, 2 * S, &mut l);
    assert_eq!(log.lock().unwrap().launches.len(), 1);
}

#[test]
fn stop_ends_a_running_child() {
    let (log, mut l, mut s) = rig();
    s.step(&on("A", "1111"), 0, &mut l);
    s.stop();
    assert_eq!(log.lock().unwrap().stops, 1);
    assert_eq!(s.status.state, "off");
}

#[test]
fn a_setting_changed_while_waiting_is_tried_at_once() {
    let (log, mut l, mut s) = rig();
    log.lock().unwrap().refuse = Some("bad name".into());
    s.step(&on("-A", "1111"), 0, &mut l);
    assert_eq!(s.status.state, "waiting");
    log.lock().unwrap().refuse = None;
    s.step(&on("-A", "1111"), S / 2, &mut l);
    assert!(
        log.lock().unwrap().launches.is_empty(),
        "the same settings wait"
    );
    s.step(&on("A", "1111"), S, &mut l);
    assert_eq!(
        log.lock().unwrap().launches.len(),
        1,
        "changed settings go at once"
    );
}

#[test]
fn a_quick_exit_late_in_the_day_is_still_quick() {
    let (log, mut l, mut s) = rig();
    let w = on("A", "1111");
    s.step(&w, 100 * S, &mut l);
    log.lock().unwrap().exit = Some("code 1".into());
    s.step(&w, 101 * S, &mut l);
    s.step(&w, 103 * S, &mut l);
    assert_eq!(log.lock().unwrap().launches.len(), 2);
    // it ran a second again: the next wait is 10 s, not a long run's 2 s
    log.lock().unwrap().exit = Some("code 1".into());
    s.step(&w, 104 * S, &mut l);
    s.step(&w, 113 * S, &mut l);
    assert_eq!(log.lock().unwrap().launches.len(), 2);
    s.step(&w, 114 * S, &mut l);
    assert_eq!(log.lock().unwrap().launches.len(), 3);
}

#[test]
fn a_killed_uxplay_that_does_not_exit_is_killed_again_after_5_s() {
    let (log, mut l, mut s) = rig();
    s.step(&on("A", "1111"), 0, &mut l);
    s.step(&on("B", "1111"), S, &mut l);
    s.step(&on("B", "1111"), 6 * S - 1, &mut l);
    assert_eq!(log.lock().unwrap().launches.len(), 1);
    assert_eq!(log.lock().unwrap().stops, 1);
    s.step(&on("B", "1111"), 6 * S, &mut l);
    let log = log.lock().unwrap();
    assert_eq!(log.stops, 2, "killed a second time");
    assert_eq!(log.launches.len(), 2);
    assert_eq!(log.launches[1][1], "B");
}

#[test]
fn switched_on_again_inside_a_wait_it_reads_waiting() {
    let (log, mut l, mut s) = rig();
    let off = Wanted {
        enabled: false,
        ..on("A", "1111")
    };
    // off while it runs, on again before the killed one exited
    s.step(&on("A", "1111"), 0, &mut l);
    s.step(&off, S, &mut l);
    assert_eq!(s.status.state, "off");
    s.step(&on("A", "1111"), S + S / 2, &mut l);
    assert_eq!(s.status.state, "waiting");
    // off and on again inside a failed start's backoff
    let (log2, mut l2, mut s2) = rig();
    log2.lock().unwrap().refuse = Some("no bundle".into());
    s2.step(&on("A", "1111"), 0, &mut l2);
    s2.step(&off, S / 2, &mut l2);
    assert_eq!(s2.status.state, "off");
    s2.step(&on("A", "1111"), S, &mut l2);
    assert_eq!(s2.status.state, "waiting");
    assert_eq!(log.lock().unwrap().launches.len(), 1);
}

#[test]
fn the_shutdown_kills_a_stopped_uxplay_that_has_not_exited_yet() {
    let (log, mut l, mut s) = rig();
    s.step(&on("A", "1111"), 0, &mut l);
    s.step(&on("B", "1111"), S, &mut l);
    assert_eq!(log.lock().unwrap().stops, 1);
    s.stop();
    assert_eq!(log.lock().unwrap().stops, 2);
    assert_eq!(s.status.state, "off");
}

/// UxPlay's own lines (commit 90adc43) of the first real cast, 26.12.2026.
#[test]
fn the_mirroring_runs_from_its_start_to_its_end() {
    let runs = Arc::new(AtomicBool::new(false));
    let mut watch = MirrorWatch::new(runs.clone());
    let mut after = |line: &str| {
        watch.line(line);
        runs.load(Ordering::Relaxed)
    };
    // The connection that only asked for the PIN.
    assert!(!after("Accepted IPv4 client on socket 6484, port 7000"));
    assert!(!after("Connection closed on socket 6484"));
    assert!(!after("Accepted IPv4 client on socket 6720, port 7000"));
    assert!(after("raop_rtp_mirror starting mirroring"));
    assert!(after("Begin streaming to GStreamer video pipeline"));
    // Another phone asks meanwhile.
    assert!(after("Accepted IPv4 client on socket 672, port 7000"));
    assert!(after("Connection closed on socket 672"));
    assert!(!after("raop_rtp_mirror->running is no longer true"));
    assert!(after("raop_rtp_mirror starting mirroring"));
}

/// Two phones are connected when the mirroring starts: which one mirrors is
/// not said, so either leaving alone ends nothing.
#[test]
fn a_phone_that_connected_just_before_the_mirroring_ends_nothing_when_it_leaves() {
    for (first, second) in [("6720", "672"), ("672", "6720")] {
        let runs = Arc::new(AtomicBool::new(false));
        let mut watch = MirrorWatch::new(runs.clone());
        watch.line("Accepted IPv4 client on socket 6720, port 7000");
        watch.line("Accepted IPv4 client on socket 672, port 7000");
        watch.line("raop_rtp_mirror starting mirroring");
        watch.line(&format!("Connection closed on socket {first}"));
        assert!(runs.load(Ordering::Relaxed), "{first} left");
        watch.line(&format!("Connection closed on socket {second}"));
        assert!(!runs.load(Ordering::Relaxed), "both left");
    }
}

/// A mirroring that broke off prints no end of its own.
#[test]
fn the_end_of_its_connection_or_of_uxplay_ends_the_mirroring() {
    let runs = Arc::new(AtomicBool::new(false));
    let mut watch = MirrorWatch::new(runs.clone());
    // The connection that only asked for the PIN is gone before it.
    watch.line("Accepted IPv6 client on socket 6484, port 7000");
    watch.line("Connection closed on socket 6484");
    watch.line("Accepted IPv6 client on socket 6720, port 7000");
    watch.line("raop_rtp_mirror starting mirroring");
    watch.line("Connection closed on socket 6720");
    assert!(!runs.load(Ordering::Relaxed));
    watch.line("raop_rtp_mirror starting mirroring");
    assert!(runs.load(Ordering::Relaxed));
    drop(watch);
    assert!(!runs.load(Ordering::Relaxed));
}
