//! The browser's command line, in one place.

use serde::{Deserialize, Serialize};

use crate::reach::Reach;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Gpu {
    /// Chromium's own choice.
    #[default]
    Auto,
    /// Direct3D 11 on Windows' software adapter (WARP).
    Warp,
    /// No GPU process work: Chromium's software compositor.
    Off,
}

/// What the command line depends on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Browser {
    pub reach: Reach,
    /// The HTTP proxy on 127.0.0.1 for everything that is opened, this PC's
    /// own names too. None: the pages go to the network by themselves.
    pub proxy: Option<u16>,
    pub gpu: Gpu,
    /// Let Chromium open the PC's sound device. Off: it gets no device at
    /// all, and the page's sound exists only in the host's callback.
    pub sound_device: bool,
    /// Give the PC an invented camera and microphone (the trial only).
    pub fake_camera: bool,
}

/// Chromium features the host never wants:
/// - `MediaRouter`, `DialMediaRouteProvider`: looking for cast devices on
///   every network adapter (mDNS and SSDP);
/// - `WebRtcHideLocalIpsWithMdns`: its mDNS responder listens on every
///   adapter; with the default-route policy no local address is shown anyway;
/// - `HardwareMediaKeyHandling`: a page would take the PC's media keys;
/// - `AutofillServerCommunication`, `NetworkTimeServiceQuerying`: what the
///   browser itself asks Google (form hints, the time); see also [`NOWHERE`].
pub const DISABLED_FEATURES: [&str; 6] = [
    "MediaRouter",
    "DialMediaRouteProvider",
    "WebRtcHideLocalIpsWithMdns",
    "HardwareMediaKeyHandling",
    "AutofillServerCommunication",
    "NetworkTimeServiceQuerying",
];

/// Where the browser finds its own Google account and search page, which it
/// asks at each start: Chromium opens no connection to this port. A page that
/// goes to Google is not concerned. One empty connection to www.google.com
/// stays, made ahead for a search.
const NOWHERE: &str = "https://localhost:1/";

pub const DISABLE_FEATURES: &str = "disable-features";

/// A switch and its value.
pub type Switch = (&'static str, Option<String>);

/// The switches of the browser process (its children get theirs from it).
/// `disable-features` is separate: CEF may have set some ([`features`]).
pub fn switches(cfg: &Browser) -> Vec<Switch> {
    let mut all: Vec<Switch> = vec![
        // A page may start its sound without a click.
        ("autoplay-policy", Some("no-user-gesture-required".into())),
        // WebRTC on the default route only, never on the Dante adapter. CEF
        // ignores a switch it does not know, and Chromium has renamed this
        // one before: the selftest's `webrtc` page proves that it works.
        (
            "webrtc-ip-handling-policy",
            Some("default_public_interface_only".into()),
        ),
        // The host never has admin rights (`win::token`), so Chromium need not
        // start itself a second time to lose them.
        ("do-not-de-elevate", None),
        // No page reaches a port of this PC.
        (
            "host-resolver-rules",
            Some(cfg.reach.resolver_rules(cfg.proxy)),
        ),
        ("disable-background-networking", None),
        ("disable-component-update", None),
        ("gaia-url", Some(NOWHERE.into())),
        ("google-base-url", Some(NOWHERE.into())),
        ("noerrdialogs", None),
    ];
    if let Some(port) = cfg.proxy {
        all.push(("proxy-server", Some(format!("http://127.0.0.1:{port}"))));
        // Chromium would go to loopback names past the proxy.
        all.push(("proxy-bypass-list", Some("<-loopback>".into())));
    }
    if !cfg.sound_device {
        all.push(("disable-audio-output", None));
    }
    if cfg.fake_camera {
        all.push(("use-fake-device-for-media-stream", None));
    }
    match cfg.gpu {
        Gpu::Auto => {}
        Gpu::Warp => {
            all.push(("use-angle", Some("d3d11-warp".into())));
            all.push(("ignore-gpu-blocklist", None));
        }
        Gpu::Off => {
            all.push(("disable-gpu", None));
            all.push(("disable-gpu-compositing", None));
        }
    }
    all
}

/// `disable-features` with ours added to what is already there.
pub fn features(existing: &str) -> String {
    let mut all: Vec<&str> = existing.split(',').filter(|f| !f.is_empty()).collect();
    for f in DISABLED_FEATURES {
        if !all.contains(&f) {
            all.push(f);
        }
    }
    all.join(",")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(edit: fn(&mut Browser)) -> Vec<&'static str> {
        let mut c = Browser::default();
        edit(&mut c);
        switches(&c).into_iter().map(|s| s.0).collect()
    }

    #[test]
    fn the_network_is_held_to_the_default_route() {
        assert!(switches(&Browser::default()).contains(&(
            "webrtc-ip-handling-policy",
            Some("default_public_interface_only".into())
        )));
    }

    #[test]
    fn with_a_proxy_nothing_goes_past_it() {
        assert!(!names(|_| ()).contains(&"proxy-server"));
        let all = switches(&Browser {
            proxy: Some(5001),
            ..Browser::default()
        });
        let of = |name| all.iter().find(|s| s.0 == name).and_then(|s| s.1.clone());
        assert_eq!(of("proxy-server").unwrap(), "http://127.0.0.1:5001");
        assert_eq!(of("proxy-bypass-list").unwrap(), "<-loopback>");
        let rules = of("host-resolver-rules").unwrap();
        assert!(rules.starts_with("MAP 127.0.0.1:5001 127.0.0.1:5001, MAP localhost"));
    }

    #[test]
    fn the_browser_itself_asks_google_nothing() {
        let all = switches(&Browser::default());
        for switch in ["gaia-url", "google-base-url"] {
            let to = Some("https://localhost:1/".to_string());
            assert!(all.contains(&(switch, to)), "{switch}");
        }
        let off = features("");
        let off: Vec<_> = off.split(',').collect();
        for f in ["AutofillServerCommunication", "NetworkTimeServiceQuerying"] {
            assert!(off.contains(&f), "{f}");
        }
    }

    #[test]
    fn no_sound_device_unless_asked_for() {
        assert!(names(|_| ()).contains(&"disable-audio-output"));
        assert!(!names(|c| c.sound_device = true).contains(&"disable-audio-output"));
    }

    #[test]
    fn the_gpu_choice_sets_its_own_switches() {
        assert!(!names(|_| ()).contains(&"disable-gpu"));
        assert!(names(|c| c.gpu = Gpu::Off).contains(&"disable-gpu"));
        let warp = names(|c| c.gpu = Gpu::Warp);
        assert!(warp.contains(&"use-angle") && !warp.contains(&"disable-gpu"));
    }

    #[test]
    fn features_keep_what_cef_had_set() {
        assert_eq!(features(""), DISABLED_FEATURES.join(","));
        let merged = features("Foo,MediaRouter");
        assert!(merged.starts_with("Foo,MediaRouter,DialMediaRouteProvider"));
        assert_eq!(merged.matches("MediaRouter,").count(), 1);
    }
}
