//! #364: UxPlay's command line, environment and output.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::*;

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
