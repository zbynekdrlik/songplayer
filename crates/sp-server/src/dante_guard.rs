//! #255 item C (ROZHODNUTÉ by dstack, the owner of the two-network
//! standard §4): SongPlayer's LAN service — HTTP `:8920` (#410 deleted the
//! remote facade `:4456`) — keeps listening on `0.0.0.0` (a bind to the LAN address
//! would break when it changes), and refuse at once every accepted
//! connection whose LOCAL address lies on the Dante network. The app must
//! be safe with the firewall off (the owner); the PC's TCP-in block is only
//! the second line.
//!
//! The Dante subnets are the env `DANTE_SUBNET` (one IPv4 CIDR or a comma
//! list, read once at start; a malformed value is one WARN and ignored)
//! plus, always, the subnet of each enabled `type: dante` audio output's
//! `ip`, taken from the host interface that holds that address. An address
//! no interface holds right now keeps the subnet the last set had for it
//! (a Dante leg that drops its address for a while), else it is refused as
//! itself, a `/32`, until an interface shows its prefix (#357: the NDI
//! address watch reads the same set). With neither, nothing is refused.
//!
//! #382: an output that names its network adapter (`dante.nic`) instead has
//! every subnet of that adapter refused, read from its current addresses
//! (`dante_guard_leg.rs`); `sp.local` asks the same guard (`mdns::lan_ipv4`).
//!
//! This file is the pure part (CIDR, containment, the set); the live
//! guard, the accept filter and the refresh task are in
//! `dante_guard_live.rs`.

use std::net::{IpAddr, Ipv4Addr};
use std::time::{Duration, Instant};

use sp_core::audio_outputs::{DanteDest, OutputEntry, OutputType};

#[path = "dante_guard_leg.rs"]
pub mod leg;
#[path = "dante_guard_live.rs"]
mod live;
pub use live::{DanteGuard, DanteRefusals, GuardedListener, LanView, Side, current, global, start};

/// The env variable naming the Dante subnet(s) (the same name the
/// Presenter uses).
pub const ENV_DANTE_SUBNET: &str = "DANTE_SUBNET";
/// At most one refusal WARN per listener per this interval.
pub const WARN_EVERY: Duration = Duration::from_secs(60);

/// An IPv4 network: its address with the host bits cleared, and its prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cidr {
    net: Ipv4Addr,
    prefix: u8,
}

/// The netmask of a prefix (0 → no bit, 32 → every bit).
fn mask(prefix: u8) -> u32 {
    u32::MAX.checked_shl(32 - u32::from(prefix)).unwrap_or(0)
}

impl Cidr {
    /// The network of `ip` under `prefix`; `None` for a prefix over 32.
    pub fn new(ip: Ipv4Addr, prefix: u8) -> Option<Cidr> {
        (prefix <= 32).then(|| Cidr {
            net: Ipv4Addr::from(u32::from(ip) & mask(prefix)),
            prefix,
        })
    }

    /// `a.b.c.d/n` (spaces around either part allowed).
    pub fn parse(s: &str) -> Option<Cidr> {
        let (ip, prefix) = s.trim().split_once('/')?;
        Cidr::new(ip.trim().parse().ok()?, prefix.trim().parse().ok()?)
    }

    pub fn contains(&self, ip: Ipv4Addr) -> bool {
        u32::from(ip) & mask(self.prefix) == u32::from(self.net)
    }
}

impl std::fmt::Display for Cidr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.net, self.prefix)
    }
}

/// A comma list of CIDRs; blank items are skipped, any other bad item makes
/// the whole value an error (it is ignored, never half-applied).
pub fn parse_list(raw: &str) -> Result<Vec<Cidr>, String> {
    raw.split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(|item| Cidr::parse(item).ok_or_else(|| format!("not an IPv4 CIDR: {item:?}")))
        .collect()
}

/// `DANTE_SUBNET`'s subnets: unset = none.
pub fn env_subnets(raw: Option<&str>) -> Result<Vec<Cidr>, String> {
    raw.map_or(Ok(Vec::new()), parse_list)
}

/// The enabled Dante outputs' places.
pub fn dante_dests(entries: &[OutputEntry]) -> Vec<DanteDest> {
    entries
        .iter()
        .filter(|e| e.enabled && e.kind == OutputType::Dante)
        .filter_map(|e| e.dante.clone())
        .collect()
}

/// An `audio_outputs_stamp` text a settings write is about to store: refused when
/// it newly names the LAN's own adapter (`leg::lan_nic`), whatever the entry's
/// switch says. Interfaces that cannot be listed refuse nothing.
#[cfg_attr(test, mutants::skip)] // glue: the stored list, the OS's interfaces and routes
pub async fn check_names(pool: &sqlx::SqlitePool, text: &str) -> Result<(), String> {
    let dests = |text: &str| -> Vec<DanteDest> {
        let entries = crate::playback::audio_out_config::parse_stored(Some(text)).entries;
        entries.into_iter().filter_map(|e| e.dante).collect()
    };
    let new = dests(text);
    if new.iter().all(|d| d.nic().is_none()) {
        return Ok(());
    }
    let key = sp_core::config::SETTING_AUDIO_OUTPUTS;
    let stored = crate::db::models::get_setting(pool, key)
        .await
        .map_err(|e| format!("reading {key} failed: {e}"))?;
    let stored = dests(&stored.unwrap_or_default());
    let read = tokio::task::spawn_blocking(|| {
        let ifaces = crate::mdns::interfaces().ok()?;
        Some((ifaces, crate::mdns::default_route_ipv4()))
    });
    let Ok(Some((ifaces, route))) = read.await else {
        return Ok(());
    };
    match leg::lan_nic(&new, &stored, &ifaces, route) {
        Some(nic) => Err(format!(
            "dante.nic \"{nic}\" is this PC's LAN adapter (it holds the default route): the dashboard would be refused on it. Name the Dante adapter, or leave the name empty and give dante.ip"
        )),
        None => Ok(()),
    }
}

/// The refused set: the env's subnets, then for every Dante output's
/// address the subnet of each interface address `(ip, prefix)` that is it,
/// each once. An address no interface holds takes the subnet of `kept` (the
/// last set) that contains it, else itself as a `/32`.
pub fn refused_set(
    env: &[Cidr],
    dante: &[Ipv4Addr],
    ifaces: &[(Ipv4Addr, u8)],
    kept: &[Cidr],
) -> Vec<Cidr> {
    let mut set = env.to_vec();
    for ip in dante {
        let held: Vec<Cidr> = ifaces
            .iter()
            .filter(|(addr, _)| addr == ip)
            .filter_map(|&(addr, prefix)| Cidr::new(addr, prefix))
            .collect();
        let subnets = if held.is_empty() {
            let kept_one = kept.iter().copied().find(|net| net.contains(*ip));
            kept_one
                .or_else(|| Cidr::new(*ip, 32))
                .into_iter()
                .collect()
        } else {
            held
        };
        for cidr in subnets {
            if !set.contains(&cidr) {
                set.push(cidr);
            }
        }
    }
    set
}

/// Whether a connection that arrived on `local` is refused (an IPv4-mapped
/// IPv6 address counts as its IPv4 one).
pub fn refuses(set: &[Cidr], local: IpAddr) -> bool {
    let v4 = match local {
        IpAddr::V4(a) => Some(a),
        IpAddr::V6(a) => a.to_ipv4_mapped(),
    };
    v4.is_some_and(|a| set.iter().any(|c| c.contains(a)))
}

/// Whether a refusal at `now` is logged (the first, then one per
/// [`WARN_EVERY`]).
pub fn warn_due(last: Option<Instant>, now: Instant) -> bool {
    last.is_none_or(|l| now.duration_since(l) >= WARN_EVERY)
}

#[cfg(test)]
#[path = "dante_guard_tests.rs"]
mod tests;
