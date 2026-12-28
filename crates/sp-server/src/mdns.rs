//! LAN `sp.local` advertisement over mDNS (#51).
//!
//! `spsnv.newlevel.media` resolves only through the Cloudflare tunnel, so when
//! the church LAN loses upstream internet mid-event the dashboard becomes
//! unreachable even though the phone and the SongPlayer host share the local
//! network — a live single-point-of-failure. This module makes sp-server
//! advertise its own LAN-local hostname `sp.local` (an mDNS A record pointing
//! at the box's routable LAN IPv4), so the dashboard is reachable at
//! `http://sp.local:<port>` with no internet and no router changes (owner
//! ROZHODNUTÉ 2026-09-13). The internet name `spsnv.newlevel.media` is handled
//! separately behind Cloudflare Access (#155) and is out of scope here.
//!
//! IP selection keeps to non-APIPA / non-loopback addresses (the intent of
//! #60's network-ready gate, deleted by #357) so the record never binds the
//! stale-APIPA failure mode described in `CLAUDE.md` (the 2026-04-27 NDI
//! incident).
//!
//! Coexistence with the NDI SDK's mDNS socket: that failure was the NDI
//! runtime binding its announce socket to a stale APIPA address once at
//! `NDIlib_initialize()` and never re-evaluating. This advertiser uses
//! `mdns-sd`, which binds `0.0.0.0:5353` with `SO_REUSEADDR` and re-announces
//! whenever the LAN IP changes, so it does not share that failure mode; the
//! two sockets coexist as standard mDNS multi-responders. This module never
//! touches the NDI path.

use std::net::Ipv4Addr;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::RwLock;
use tracing::{info, warn};

use crate::dante_guard::leg::Iface;
use crate::dante_guard::{LanView, refuses};

/// mDNS service type advertised. `_http._tcp` so a browser / OS mDNS resolver
/// answers a direct A query for [`MDNS_HOSTNAME`] below.
const MDNS_SERVICE_TYPE: &str = "_http._tcp.local.";
/// Instance name under the service type.
const MDNS_INSTANCE: &str = "SongPlayer";
/// Fully-qualified `.local.` host the A record is published under. A phone
/// typing `http://sp.local:<port>` resolves THIS name.
const MDNS_HOSTNAME: &str = "sp.local.";
/// Bare host used to build the user-facing LAN URL (no trailing dot).
const LAN_HOSTNAME: &str = "sp.local";
/// Interval between LAN-IP re-checks — catches a DHCP lease change and the
/// boot-before-DHCP case (the same window issue #60 handles for NDI).
const REANNOUNCE_INTERVAL: Duration = Duration::from_secs(30);
/// How long one read of the LAN address may take.
const LAN_READ_WAIT: Duration = Duration::from_secs(2);

/// Settings key: value `"false"` (also `0`/`off`/`no`) disables the whole LAN
/// mDNS advertisement. Absent or anything else = enabled. Read once at
/// startup, so a change needs a restart.
pub const SETTING_LAN_MDNS_ENABLED: &str = "lan_mdns_enabled";

/// LAN address surfaced to the dashboard via `/api/v1/status`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LanStatus {
    /// `http://sp.local:<port>` while the mDNS record is actively advertised;
    /// `None` when disabled, registration failed, or no LAN IP yet.
    pub lan_url: Option<String>,
    /// The box's current routable LAN IPv4 as a raw fallback for display;
    /// `None` when none detected.
    pub lan_ip: Option<String>,
}

/// Shared, cloneable handle to the current LAN status. Written by the mDNS
/// task, read by the `/api/v1/status` handler.
pub type LanStatusHandle = Arc<RwLock<LanStatus>>;

/// Construct a fresh, empty status handle for [`crate::AppState`].
pub fn new_status_handle() -> LanStatusHandle {
    Arc::new(RwLock::new(LanStatus::default()))
}

/// `true` for a regular routable LAN IPv4 — not loopback, not link-local
/// (APIPA `169.254/16`), not unspecified (`0.0.0.0`): the non-APIPA /
/// non-loopback intent of #60's network-ready gate (deleted by #357; NDI's
/// own rule is now `playback::ndi_runtime::bindable`).
pub(crate) fn is_real_lan_ipv4(addr: Ipv4Addr) -> bool {
    !addr.is_loopback() && !addr.is_link_local() && !addr.is_unspecified()
}

/// Choose ONE canonical LAN IPv4 to advertise from candidate interface
/// addresses.
///
/// `default_route` is the address the OS sends from toward an outside
/// destination ([`default_route_ipv4`]). On a two-network PC (#255, dstack's
/// two-network standard) the LAN leg holds the only default route and the
/// Dante leg none, so that address IS the LAN leg; it wins whenever the host
/// really holds it as a routable address. Without one (no default route yet,
/// a one-NIC box with no gateway) the old rule: an RFC1918 private address,
/// deterministically the lowest so a multi-NIC box is stable across
/// restarts; else the lowest other routable address; `None` when only
/// loopback / APIPA / empty.
pub(crate) fn select_lan_ipv4(
    addrs: &[Ipv4Addr],
    default_route: Option<Ipv4Addr>,
) -> Option<Ipv4Addr> {
    let mut reals: Vec<Ipv4Addr> = addrs
        .iter()
        .copied()
        .filter(|a| is_real_lan_ipv4(*a))
        .collect();
    if reals.is_empty() {
        return None;
    }
    reals.sort_unstable();
    if let Some(route) = default_route
        && reals.contains(&route)
    {
        return Some(route);
    }
    // `reals` is sorted, so the first private is the lowest private; if none is
    // private, fall back to the lowest routable address.
    if let Some(private) = reals.iter().copied().find(|a| a.is_private()) {
        return Some(private);
    }
    reals.first().copied()
}

/// The LAN address `sp.local` may name, from one read of the PC's addresses
/// judged by the Dante guard (#382): never one in a Dante subnet. While the
/// guard does not know which card is Dante's, only the default route's
/// address is trusted; [`select_lan_ipv4`]'s guess without one named the
/// Dante card for 30 s on 22.12.2026, when the LAN lease was gone and the
/// card had just got a new address.
pub(crate) fn lan_ipv4(view: &LanView, default_route: Option<Ipv4Addr>) -> Option<Ipv4Addr> {
    let lan: Vec<Ipv4Addr> = view
        .adapters
        .iter()
        .map(|i| i.ip)
        .filter(|ip| !refuses(&view.refused, (*ip).into()))
        .collect();
    if view.known {
        return select_lan_ipv4(&lan, default_route);
    }
    default_route.filter(|route| is_real_lan_ipv4(*route) && lan.contains(route))
}

/// Every IPv4 address on the host's interfaces with its adapter's name
/// (Windows: the alias) and prefix length, via `if-addrs` (the same crate
/// `mdns-sd` uses internally). Nothing is filtered.
#[cfg_attr(test, mutants::skip)] // the OS's interface table; what reads it is tested pure
pub(crate) fn interfaces() -> std::io::Result<Vec<Iface>> {
    Ok(if_addrs::get_if_addrs()?
        .into_iter()
        .filter_map(|iface| match iface.addr {
            if_addrs::IfAddr::V4(v4) => Some(Iface {
                name: iface.name,
                ip: v4.ip,
                prefix: v4.prefixlen,
                index: iface.index,
            }),
            if_addrs::IfAddr::V6(_) => None,
        })
        .collect())
}

/// Current best LAN IPv4 to advertise, or `None` if the host has no routable
/// IPv4 yet (e.g. booted before DHCP completed — the periodic re-check picks
/// it up once it appears).
// mutants::skip — composes the OS probes with the pure `lan_ipv4`, which is
// mutation-covered directly.
#[cfg_attr(test, mutants::skip)]
fn current_lan_ipv4() -> Option<Ipv4Addr> {
    lan_ipv4(&crate::dante_guard::current()?, default_route_ipv4())
}

/// The LAN address now, `last` while the PC does not answer.
#[cfg_attr(test, mutants::skip)] // `lan_ipv4_now` on the OS's own reading
pub(crate) async fn lan_ipv4_or(last: Option<Ipv4Addr>) -> Option<Ipv4Addr> {
    lan_ipv4_now(last, current_lan_ipv4).await
}

/// `read` (the PC's addresses: a system call that can hang) off the async
/// threads; `last` when it gives no answer in [`LAN_READ_WAIT`].
async fn lan_ipv4_now(
    last: Option<Ipv4Addr>,
    read: impl FnOnce() -> Option<Ipv4Addr> + Send + 'static,
) -> Option<Ipv4Addr> {
    let reading = tokio::task::spawn_blocking(read);
    match tokio::time::timeout(LAN_READ_WAIT, reading).await {
        Ok(Ok(ip)) => ip,
        Ok(Err(e)) => {
            warn!("mdns: reading the LAN address failed ({e}); the last one is kept");
            last
        }
        Err(_) => last, // the guard says that listings hang
    }
}

/// The IPv4 the OS would send from toward an outside address, i.e. the
/// address of the interface that holds the default route. A UDP `connect`
/// only asks the routing table: no packet is sent. `None` when there is no
/// default route (or the socket cannot be made).
// mutants::skip — the OS's routing table; the decision is `select_lan_ipv4`.
#[cfg_attr(test, mutants::skip)]
pub(crate) fn default_route_ipv4() -> Option<Ipv4Addr> {
    let socket = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    // TEST-NET-2 (RFC 5737): never local, so only the default route reaches it.
    socket.connect((Ipv4Addr::new(198, 51, 100, 1), 9)).ok()?;
    match socket.local_addr().ok()?.ip() {
        std::net::IpAddr::V4(v4) if !v4.is_unspecified() => Some(v4),
        _ => None,
    }
}

/// Build the `ServiceInfo` for the `sp.local` A record at `ip`. Registering it
/// makes the daemon answer both `_http._tcp.local.` browse queries and direct
/// A queries for `sp.local`.
pub(crate) fn build_service_info(
    ip: Ipv4Addr,
    port: u16,
) -> Result<mdns_sd::ServiceInfo, mdns_sd::Error> {
    mdns_sd::ServiceInfo::new(
        MDNS_SERVICE_TYPE,
        MDNS_INSTANCE,
        MDNS_HOSTNAME,
        std::net::IpAddr::V4(ip),
        port,
        &[("path", "/")][..],
    )
}

/// The user-facing LAN URL for the given port.
fn lan_url(port: u16) -> String {
    format!("http://{LAN_HOSTNAME}:{port}")
}

/// Minimal seam over the mDNS daemon so [`reconcile`] — the register /
/// re-register / clear state machine — is unit-testable with a call-recording
/// fake (the real `ServiceDaemon` opens a socket and can't run in CI). This is
/// the one piece of logic that mirrors the same-name-conflict trap the
/// `CLAUDE.md` NDI note warns about, so it must be tested. Errors are reduced
/// to a `String` (all `reconcile` does with them is log) so the fake needn't
/// construct an `mdns_sd::Error`.
pub(crate) trait MdnsRegistrar {
    fn register_service(&self, info: mdns_sd::ServiceInfo) -> Result<(), String>;
    fn unregister_service(&self, fullname: &str) -> Result<(), String>;
    /// Answer and announce on the interface holding `ip` alone (#255: never
    /// on a Dante leg).
    fn pin_interface(&self, ip: Ipv4Addr) -> Result<(), String>;
}

impl MdnsRegistrar for mdns_sd::ServiceDaemon {
    fn register_service(&self, info: mdns_sd::ServiceInfo) -> Result<(), String> {
        // Inherent `ServiceDaemon::register` — the differently-named trait
        // method above means no recursion / no name collision.
        self.register(info).map_err(|e| e.to_string())
    }
    fn unregister_service(&self, fullname: &str) -> Result<(), String> {
        self.unregister(fullname)
            .map(|_rx| ())
            .map_err(|e| e.to_string())
    }
    // mutants::skip — the real daemon opens sockets (no CI test can run it);
    // the order of pin and register is `reconcile`'s, tested over the fake.
    #[cfg_attr(test, mutants::skip)]
    fn pin_interface(&self, ip: Ipv4Addr) -> Result<(), String> {
        // mdns-sd applies its selections in order, the last match winning:
        // every interface off, then the one holding `ip` on again.
        self.disable_interface(mdns_sd::IfKind::All)
            .and_then(|()| self.enable_interface(mdns_sd::IfKind::Addr(std::net::IpAddr::V4(ip))))
            .map_err(|e| e.to_string())
    }
}

/// Spawn the LAN `sp.local` mDNS advertiser. Reads [`SETTING_LAN_MDNS_ENABLED`]
/// (default enabled); when disabled, logs and does nothing (the dashboard then
/// shows no LAN address). Otherwise spawns a background task that registers the
/// `sp.local` A record for the current LAN IP, re-registers whenever the IP
/// changes or first appears, and deregisters + shuts the daemon down on the
/// shutdown broadcast. Never panics; any failure degrades to no advertisement.
pub async fn spawn_lan_mdns(
    pool: sqlx::SqlitePool,
    port: u16,
    status: LanStatusHandle,
    shutdown: tokio::sync::broadcast::Receiver<()>,
) {
    let enabled = match crate::db::models::get_setting(&pool, SETTING_LAN_MDNS_ENABLED).await {
        Ok(Some(v)) => setting_enabled(&v),
        Ok(None) => true,
        Err(e) => {
            warn!("mdns: could not read {SETTING_LAN_MDNS_ENABLED} ({e}); defaulting to enabled");
            true
        }
    };
    if !enabled {
        info!("mdns: LAN sp.local advertisement disabled by {SETTING_LAN_MDNS_ENABLED}");
        return;
    }
    tokio::spawn(run_lan_mdns(port, status, shutdown));
}

/// Interpret a stored [`SETTING_LAN_MDNS_ENABLED`] value. Off only for an
/// explicit falsey token; everything else (incl. an unexpected value) stays
/// enabled — resilience should fail ON, not silently off.
pub(crate) fn setting_enabled(value: &str) -> bool {
    !matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "false" | "0" | "off" | "no"
    )
}

/// The advertiser loop. Owns the `ServiceDaemon` for its whole lifetime.
// mutants::skip — the real daemon opens sockets (no CI test can run it); what
// it does with an address is `reconcile`'s, tested over the fake.
#[cfg_attr(test, mutants::skip)]
async fn run_lan_mdns(
    port: u16,
    status: LanStatusHandle,
    mut shutdown: tokio::sync::broadcast::Receiver<()>,
) {
    let daemon = match mdns_sd::ServiceDaemon::new() {
        Ok(d) => d,
        Err(e) => {
            warn!("mdns: could not start mDNS daemon ({e}); sp.local will not be advertised");
            return;
        }
    };

    // The IP currently advertised (None = nothing registered) + the fullname
    // of the registered service, needed to unregister it.
    let mut advertised_ip: Option<Ipv4Addr> = None;
    let mut advertised_fullname: Option<String> = None;

    let mut ticker = tokio::time::interval(REANNOUNCE_INTERVAL);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    loop {
        let ip = lan_ipv4_now(advertised_ip, current_lan_ipv4).await;
        if ip != advertised_ip {
            reconcile(
                &daemon,
                port,
                ip,
                &mut advertised_ip,
                &mut advertised_fullname,
                &status,
            )
            .await;
        }

        tokio::select! {
            _ = shutdown.recv() => {
                info!("mdns: shutdown — deregistering sp.local");
                break;
            }
            _ = ticker.tick() => {}
        }
    }

    // Graceful goodbye: deregister then shut the daemon thread down.
    if let Some(fullname) = advertised_fullname.take() {
        match daemon.unregister(&fullname) {
            Ok(rx) => {
                let _ = tokio::time::timeout(Duration::from_secs(2), rx.recv_async()).await;
                info!("mdns: deregistered {fullname}");
            }
            Err(e) => warn!("mdns: unregister failed: {e}"),
        }
    }
    if let Err(e) = daemon.shutdown() {
        warn!("mdns: daemon shutdown failed: {e}");
    }
    *status.write().await = LanStatus::default();
}

/// Register (or clear) the `sp.local` record so it matches `ip`, unregistering
/// any stale record first (a same-name re-register would otherwise conflict —
/// the exact trap the `CLAUDE.md` NDI note warns about). Keeps
/// `advertised_ip` / `advertised_fullname` and the shared status in sync.
async fn reconcile<D: MdnsRegistrar>(
    daemon: &D,
    port: u16,
    ip: Option<Ipv4Addr>,
    advertised_ip: &mut Option<Ipv4Addr>,
    advertised_fullname: &mut Option<String>,
    status: &LanStatusHandle,
) {
    if let Some(old) = advertised_fullname.take()
        && let Err(e) = daemon.unregister_service(&old)
    {
        warn!("mdns: unregister of stale record failed: {e}");
    }

    let Some(new_ip) = ip else {
        warn!("mdns: no routable LAN IPv4 available yet; sp.local not advertised");
        *advertised_ip = None;
        *status.write().await = LanStatus::default();
        return;
    };

    match build_service_info(new_ip, port) {
        Ok(info) => {
            let fullname = info.get_fullname().to_string();
            if let Err(e) = daemon.pin_interface(new_ip) {
                warn!("mdns: could not pin sp.local to the interface of {new_ip}: {e}");
            }
            match daemon.register_service(info) {
                Ok(()) => {
                    let url = lan_url(port);
                    info!("mdns: advertising {MDNS_HOSTNAME} A={new_ip} -> {url}");
                    *advertised_ip = Some(new_ip);
                    *advertised_fullname = Some(fullname);
                    *status.write().await = LanStatus {
                        lan_url: Some(url),
                        lan_ip: Some(new_ip.to_string()),
                    };
                }
                Err(e) => {
                    warn!("mdns: register of sp.local A={new_ip} failed: {e}");
                    // Retry on the next tick; still surface the raw IP fallback.
                    *advertised_ip = None;
                    *status.write().await = LanStatus {
                        lan_url: None,
                        lan_ip: Some(new_ip.to_string()),
                    };
                }
            }
        }
        Err(e) => {
            warn!("mdns: could not build sp.local service info for {new_ip}: {e}");
            *advertised_ip = None;
            *status.write().await = LanStatus {
                lan_url: None,
                lan_ip: Some(new_ip.to_string()),
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_real_rejects_loopback_apipa_unspecified() {
        assert!(!is_real_lan_ipv4(Ipv4Addr::new(127, 0, 0, 1)));
        // The exact NDI production APIPA address from the 2026-04-27 incident.
        assert!(!is_real_lan_ipv4(Ipv4Addr::new(169, 254, 144, 214)));
        assert!(!is_real_lan_ipv4(Ipv4Addr::new(169, 254, 0, 1)));
        assert!(!is_real_lan_ipv4(Ipv4Addr::UNSPECIFIED));
    }

    #[test]
    fn is_real_accepts_private_and_public() {
        // The actual production LAN address.
        assert!(is_real_lan_ipv4(Ipv4Addr::new(10, 77, 9, 201)));
        assert!(is_real_lan_ipv4(Ipv4Addr::new(192, 168, 1, 50)));
        assert!(is_real_lan_ipv4(Ipv4Addr::new(172, 16, 0, 1)));
        // A public address still counts as routable.
        assert!(is_real_lan_ipv4(Ipv4Addr::new(8, 8, 8, 8)));
    }

    #[test]
    fn select_returns_none_when_no_real_addr() {
        assert_eq!(select_lan_ipv4(&[], None), None);
        assert_eq!(
            select_lan_ipv4(
                &[Ipv4Addr::new(127, 0, 0, 1), Ipv4Addr::new(169, 254, 1, 2)],
                None
            ),
            None
        );
    }

    #[test]
    fn select_prefers_private_over_public() {
        // Even though 8.8.8.8 sorts lowest, the private LAN address wins.
        let got = select_lan_ipv4(
            &[Ipv4Addr::new(8, 8, 8, 8), Ipv4Addr::new(10, 77, 9, 201)],
            None,
        );
        assert_eq!(got, Some(Ipv4Addr::new(10, 77, 9, 201)));
    }

    #[test]
    fn select_is_deterministic_lowest_private() {
        // Multi-NIC box: pick the lowest private deterministically, ignore APIPA.
        let got = select_lan_ipv4(
            &[
                Ipv4Addr::new(192, 168, 1, 50),
                Ipv4Addr::new(10, 77, 9, 201),
                Ipv4Addr::new(169, 254, 1, 2),
            ],
            None,
        );
        assert_eq!(got, Some(Ipv4Addr::new(10, 77, 9, 201)));
    }

    #[test]
    fn select_falls_back_to_lowest_public_when_no_private() {
        let got = select_lan_ipv4(
            &[Ipv4Addr::new(203, 0, 113, 9), Ipv4Addr::new(8, 8, 8, 8)],
            None,
        );
        assert_eq!(got, Some(Ipv4Addr::new(8, 8, 8, 8)));
    }

    /// #255: resolume-snv 10.11.2026 — LAN 10.77.9.201 (default route) and
    /// the Dante VLAN leg 10.77.7.107 (no gateway). The lowest private
    /// address is the Dante leg; the default route's address must win.
    #[test]
    fn select_takes_the_default_route_address_over_a_lower_dante_leg() {
        let lan = Ipv4Addr::new(10, 77, 9, 201);
        let dante = Ipv4Addr::new(10, 77, 7, 107);
        assert_eq!(select_lan_ipv4(&[dante, lan], Some(lan)), Some(lan));
        assert_eq!(select_lan_ipv4(&[lan, dante], Some(lan)), Some(lan));
    }

    /// A default-route address that is also the lowest private one is taken
    /// (the one-NIC box).
    #[test]
    fn select_takes_the_default_route_address_when_it_is_also_the_lowest() {
        let lan = Ipv4Addr::new(10, 77, 9, 201);
        let other = Ipv4Addr::new(192, 168, 1, 50);
        assert_eq!(select_lan_ipv4(&[other, lan], Some(lan)), Some(lan));
    }

    /// A route address the host does not hold, or one that is not routable,
    /// never wins: the old rule decides.
    #[test]
    fn select_ignores_a_default_route_address_the_host_does_not_hold() {
        let a = Ipv4Addr::new(10, 77, 9, 201);
        let b = Ipv4Addr::new(192, 168, 1, 50);
        assert_eq!(
            select_lan_ipv4(&[b, a], Some(Ipv4Addr::new(172, 16, 0, 9))),
            Some(a)
        );
        let apipa = Ipv4Addr::new(169, 254, 1, 2);
        assert_eq!(select_lan_ipv4(&[b, apipa], Some(apipa)), Some(b));
        assert_eq!(select_lan_ipv4(&[apipa], Some(apipa)), None);
    }

    /// A public default-route address beats a private interface (a box whose
    /// LAN leg is public is still reached on its LAN leg).
    #[test]
    fn select_takes_a_public_default_route_address_over_a_private_one() {
        let public = Ipv4Addr::new(203, 0, 113, 9);
        let private = Ipv4Addr::new(10, 77, 7, 107);
        assert_eq!(
            select_lan_ipv4(&[private, public], Some(public)),
            Some(public)
        );
    }

    #[test]
    fn build_service_info_publishes_sp_local_a_record() {
        let ip = Ipv4Addr::new(10, 77, 9, 201);
        let info = build_service_info(ip, 8920).expect("service info builds");
        assert_eq!(info.get_hostname(), MDNS_HOSTNAME);
        assert_eq!(info.get_port(), 8920);
        assert!(info.get_fullname().contains(MDNS_INSTANCE));
        assert!(info.get_fullname().contains("_http._tcp.local."));
        assert!(
            info.get_addresses()
                .iter()
                .any(|a| *a == std::net::IpAddr::V4(ip)),
            "the constructed A record must carry the selected LAN IP"
        );
    }

    #[test]
    fn lan_url_uses_sp_local_and_port() {
        assert_eq!(lan_url(8920), "http://sp.local:8920");
        assert_eq!(lan_url(1234), "http://sp.local:1234");
    }

    #[test]
    fn setting_enabled_default_and_falsey_tokens() {
        // Enabled for anything that is not an explicit falsey token.
        assert!(setting_enabled("true"));
        assert!(setting_enabled("1"));
        assert!(setting_enabled("on"));
        assert!(setting_enabled("anything"));
        // Disabled only for the explicit falsey tokens (case / whitespace tolerant).
        assert!(!setting_enabled("false"));
        assert!(!setting_enabled("FALSE"));
        assert!(!setting_enabled("  off "));
        assert!(!setting_enabled("0"));
        assert!(!setting_enabled("no"));
    }

    // --- reconcile state-machine tests -----------------------------------
    // The register / re-register / clear logic is the one piece that mirrors
    // the same-name-conflict trap the CLAUDE.md NDI note warns about, so it is
    // covered here via a call-recording fake (the real ServiceDaemon opens a
    // socket and can't run in CI).

    #[derive(Default)]
    struct FakeDaemon {
        registered: std::sync::Mutex<Vec<String>>,
        unregistered: std::sync::Mutex<Vec<String>>,
        /// Every call in order: `pin <ip>`, `register`, `unregister`.
        calls: std::sync::Mutex<Vec<String>>,
        fail_register: bool,
    }

    impl MdnsRegistrar for FakeDaemon {
        fn register_service(&self, info: mdns_sd::ServiceInfo) -> Result<(), String> {
            self.calls.lock().unwrap().push("register".into());
            if self.fail_register {
                return Err("simulated register failure".into());
            }
            self.registered
                .lock()
                .unwrap()
                .push(info.get_fullname().to_string());
            Ok(())
        }
        fn unregister_service(&self, fullname: &str) -> Result<(), String> {
            self.calls.lock().unwrap().push("unregister".into());
            self.unregistered.lock().unwrap().push(fullname.to_string());
            Ok(())
        }
        fn pin_interface(&self, ip: Ipv4Addr) -> Result<(), String> {
            self.calls.lock().unwrap().push(format!("pin {ip}"));
            Ok(())
        }
    }

    /// #255: the daemon is pinned to the advertised address's interface
    /// BEFORE the record goes out, so it is never announced on the Dante
    /// leg; an IP change pins the new interface before its register.
    #[tokio::test]
    async fn reconcile_pins_the_interface_before_each_register() {
        let daemon = FakeDaemon::default();
        let status = new_status_handle();
        let mut advertised_ip = None;
        let mut advertised_fullname = None;
        for ip in [some_ip(10, 77, 9, 201), some_ip(10, 77, 9, 202)] {
            reconcile(
                &daemon,
                8920,
                ip,
                &mut advertised_ip,
                &mut advertised_fullname,
                &status,
            )
            .await;
        }
        assert_eq!(
            daemon.calls.lock().unwrap().as_slice(),
            &[
                "pin 10.77.9.201",
                "register",
                "unregister",
                "pin 10.77.9.202",
                "register",
            ]
        );
    }

    /// No address: nothing pinned, nothing registered.
    #[tokio::test]
    async fn reconcile_with_no_ip_pins_nothing() {
        let daemon = FakeDaemon::default();
        let status = new_status_handle();
        let mut advertised_ip = None;
        let mut advertised_fullname = None;
        reconcile(
            &daemon,
            8920,
            None,
            &mut advertised_ip,
            &mut advertised_fullname,
            &status,
        )
        .await;
        assert!(daemon.calls.lock().unwrap().is_empty());
    }

    fn some_ip(a: u8, b: u8, c: u8, d: u8) -> Option<Ipv4Addr> {
        Some(Ipv4Addr::new(a, b, c, d))
    }

    #[tokio::test]
    async fn reconcile_first_registers_and_publishes_status() {
        let daemon = FakeDaemon::default();
        let status = new_status_handle();
        let mut advertised_ip = None;
        let mut advertised_fullname = None;

        reconcile(
            &daemon,
            8920,
            some_ip(10, 77, 9, 201),
            &mut advertised_ip,
            &mut advertised_fullname,
            &status,
        )
        .await;

        assert_eq!(advertised_ip, some_ip(10, 77, 9, 201));
        assert!(advertised_fullname.is_some());
        assert_eq!(daemon.registered.lock().unwrap().len(), 1);
        assert!(daemon.unregistered.lock().unwrap().is_empty());
        let s = status.read().await.clone();
        assert_eq!(s.lan_url.as_deref(), Some("http://sp.local:8920"));
        assert_eq!(s.lan_ip.as_deref(), Some("10.77.9.201"));
    }

    #[tokio::test]
    async fn reconcile_ip_change_unregisters_old_then_registers_new() {
        let daemon = FakeDaemon::default();
        let status = new_status_handle();
        let mut advertised_ip = None;
        let mut advertised_fullname = None;

        reconcile(
            &daemon,
            8920,
            some_ip(10, 0, 0, 1),
            &mut advertised_ip,
            &mut advertised_fullname,
            &status,
        )
        .await;
        let first_fullname = advertised_fullname.clone().expect("registered");

        // DHCP hands out a new lease.
        reconcile(
            &daemon,
            8920,
            some_ip(10, 0, 0, 2),
            &mut advertised_ip,
            &mut advertised_fullname,
            &status,
        )
        .await;

        assert_eq!(advertised_ip, some_ip(10, 0, 0, 2));
        // The old record is torn down before the new one registers (the
        // same-name trap the CLAUDE.md NDI note warns about).
        assert_eq!(
            daemon.unregistered.lock().unwrap().as_slice(),
            &[first_fullname]
        );
        assert_eq!(daemon.registered.lock().unwrap().len(), 2);
        assert_eq!(status.read().await.lan_ip.as_deref(), Some("10.0.0.2"));
    }

    #[tokio::test]
    async fn reconcile_register_failure_falls_back_to_ip_only() {
        let daemon = FakeDaemon {
            fail_register: true,
            ..Default::default()
        };
        let status = new_status_handle();
        let mut advertised_ip = None;
        let mut advertised_fullname = None;

        reconcile(
            &daemon,
            8920,
            some_ip(10, 0, 0, 1),
            &mut advertised_ip,
            &mut advertised_fullname,
            &status,
        )
        .await;

        // Not advertised (so the next tick retries), but the raw IP is surfaced.
        assert_eq!(advertised_ip, None);
        assert!(advertised_fullname.is_none());
        let s = status.read().await.clone();
        assert_eq!(s.lan_url, None);
        assert_eq!(s.lan_ip.as_deref(), Some("10.0.0.1"));
    }

    #[tokio::test]
    async fn reconcile_no_ip_clears_advertisement() {
        let daemon = FakeDaemon::default();
        let status = new_status_handle();
        let mut advertised_ip = None;
        let mut advertised_fullname = None;
        reconcile(
            &daemon,
            8920,
            some_ip(10, 0, 0, 1),
            &mut advertised_ip,
            &mut advertised_fullname,
            &status,
        )
        .await;
        assert!(advertised_fullname.is_some());

        // Network drops — no routable IP.
        reconcile(
            &daemon,
            8920,
            None,
            &mut advertised_ip,
            &mut advertised_fullname,
            &status,
        )
        .await;

        assert_eq!(advertised_ip, None);
        assert!(advertised_fullname.is_none());
        assert_eq!(daemon.unregistered.lock().unwrap().len(), 1);
        assert_eq!(*status.read().await, LanStatus::default());
    }
}

#[cfg(test)]
#[path = "mdns_tests_dante.rs"]
mod tests_dante;
