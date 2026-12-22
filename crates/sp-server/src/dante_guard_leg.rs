//! #382: where Dante lives on this PC, decided over one read of the PC's
//! IPv4 addresses (pure; the live read is `mdns::interfaces`).
//!
//! A Dante output names either an address (`dante.ip`) or its network
//! adapter (`dante.nic`, the Windows name, e.g. `Dante70`). Naming an
//! adapter says the WHOLE adapter is Dante's: every subnet on it is refused
//! by the LAN services, never bound by NDI and never named by `sp.local`,
//! and the output follows its address through a renumbering. A PC whose LAN
//! and Dante addresses share one adapter names the address instead. In a
//! subnet another adapter is on too, only the named adapter's own address is
//! refused. While the named adapter is not known by any subnet, the typed
//! address beside it counts as one with no name ([`lost_nets`]).
//!
//! An adapter renamed in Windows is still Dante's for the guard: by its
//! index, else by the address it took over ([`nic_nets`]). Renamed while
//! SongPlayer did not run, nothing tells which one it is: only the default
//! route's address is served then ([`all_but_lan`]). The output itself waits
//! with `no_adapter` for a corrected name.
//!
//! A link-local address (169.254/16) is no address of the adapter: Windows
//! gives one while a lease is missing.

use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sp_core::audio_outputs::DanteDest;

use super::Cidr;

/// How long the adapter's addresses must have stood unchanged before the
/// output goes to one that is not its entry's `ip` (NDI's `SETTLE_MS`): the
/// interface list names Preferred addresses only, so one read can miss an
/// address the adapter still has.
pub const SETTLE: Duration = Duration::from_secs(5);

/// One IPv4 address of one of the PC's network adapters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Iface {
    /// The adapter's name (Windows: its alias).
    pub name: String,
    pub ip: Ipv4Addr,
    pub prefix: u8,
    /// The adapter's index: Windows keeps it through a rename.
    pub index: Option<u32>,
}

/// Why a named adapter gives the output no address now. Every one is a calm
/// wait: the output looks again by itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum NoPlace {
    /// Windows knows no adapter of that name; `present`: those that hold an
    /// address.
    NoAdapter { nic: String, present: Vec<String> },
    /// The adapter holds no address (or only a link-local one).
    NoAddress { nic: String },
    /// The adapter holds only `ip`, which is not the entry's address, for less
    /// than [`SETTLE`].
    Settling { nic: String, ip: Ipv4Addr },
    /// The adapter holds several and `dante.ip` names none of them.
    ManyAddresses { nic: String, count: usize },
}

impl NoPlace {
    /// A stable code (the dashboard maps it to Slovak).
    pub fn code(&self) -> &'static str {
        match self {
            Self::NoAdapter { .. } => "no_adapter",
            Self::NoAddress { .. } => "no_address",
            Self::Settling { .. } => "address_settling",
            Self::ManyAddresses { .. } => "many_addresses",
        }
    }

    /// The server's text (English, like every API reason).
    pub fn text(&self) -> String {
        match self {
            Self::NoAdapter { nic, present } => {
                let present = if present.is_empty() {
                    "none".to_string()
                } else {
                    present.join(", ")
                };
                format!(
                    "no network adapter of this PC is named \"{nic}\" (adapters with an address: {present})"
                )
            }
            Self::NoAddress { nic } => {
                format!("the network adapter \"{nic}\" has no IPv4 address yet")
            }
            Self::Settling { nic, ip } => format!(
                "the network adapter \"{nic}\" holds {ip}, not the entry's address: the output starts on it once it has held for {} s",
                SETTLE.as_secs()
            ),
            Self::ManyAddresses { nic, count } => format!(
                "the network adapter \"{nic}\" has {count} IPv4 addresses and dante.ip names none of them"
            ),
        }
    }
}

/// Whether two adapter names are one adapter: Windows' names are
/// case-blind.
fn same_nic(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

/// The addresses the adapter `nic` holds, link-local ones left out.
fn on_nic<'a>(nic: &'a str, ifaces: &'a [Iface]) -> impl Iterator<Item = &'a Iface> {
    ifaces
        .iter()
        .filter(move |i| same_nic(&i.name, nic) && !i.ip.is_link_local())
}

/// The address an output on the adapter `nic` runs on: the adapter's only
/// one; of several, `preferred` (the entry's `dante.ip`).
pub fn pick(nic: &str, preferred: Option<Ipv4Addr>, ifaces: &[Iface]) -> Result<Ipv4Addr, NoPlace> {
    let held: Vec<Ipv4Addr> = on_nic(nic, ifaces).map(|i| i.ip).collect();
    match held[..] {
        [] => Err(NoPlace::NoAddress {
            nic: nic.to_string(),
        }),
        [one] => Ok(one),
        _ => preferred
            .filter(|ip| held.contains(ip))
            .ok_or_else(|| NoPlace::ManyAddresses {
                nic: nic.to_string(),
                count: held.len(),
            }),
    }
}

/// The names of the adapters that hold an address, each once.
pub fn names(ifaces: &[Iface]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for i in ifaces {
        if !names.contains(&i.name) {
            names.push(i.name.clone());
        }
    }
    names
}

/// What a running output's address did on its adapter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Follow {
    /// The adapter holds it.
    Held,
    /// The adapter holds no address now: the device keeps running and is
    /// back with the address (a leg that drops its address for seconds).
    Gone,
    /// The device belongs on another one ([`pick`]): it must start again.
    Moved,
}

/// The adapter's addresses and since when they stand unchanged.
#[derive(Debug, Default)]
pub struct Settle(Option<(Vec<Ipv4Addr>, Instant)>);

impl Settle {
    /// The adapter `nic` as of a read at `now`.
    pub fn read(&mut self, nic: &str, ifaces: &[Iface], now: Instant) {
        let mut held: Vec<Ipv4Addr> = on_nic(nic, ifaces).map(|i| i.ip).collect();
        held.sort_unstable();
        if self.0.as_ref().is_none_or(|(last, _)| *last != held) {
            self.0 = Some((held, now));
        }
    }

    /// Whether they stood for [`SETTLE`].
    pub fn settled(&self, now: Instant) -> bool {
        let since = self.0.as_ref().map(|(_, since)| *since);
        since.is_some_and(|since| now.duration_since(since) >= SETTLE)
    }
}

/// Follow the address `at` of a device running on the adapter `nic`, whose
/// entry prefers `preferred`: a device off that address goes back to it.
pub fn follow(nic: &str, preferred: Option<Ipv4Addr>, at: Ipv4Addr, ifaces: &[Iface]) -> Follow {
    let stays = match pick(nic, preferred, ifaces) {
        Ok(ip) => ip == at,
        Err(NoPlace::ManyAddresses { .. }) => on_nic(nic, ifaces).any(|i| i.ip == at),
        Err(_) => return Follow::Gone,
    };
    if stays { Follow::Held } else { Follow::Moved }
}

/// The refused networks of one named adapter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NicNets {
    pub nic: String,
    /// The name it is listed under: `nic`, or its new one after a rename.
    pub listed: String,
    /// Its index as last listed.
    pub index: Option<u32>,
    /// Its own subnets: those of its addresses now, or, while it has none of
    /// its own, the ones it had last.
    pub nets: Vec<Cidr>,
    /// Its addresses in a subnet another adapter is on too (a LAN lease on
    /// the Dante card), each alone (`/32`): the other adapter keeps serving.
    pub shared: Vec<Cidr>,
    /// The addresses it held last in `nets`.
    pub held: Vec<Ipv4Addr>,
    /// The other adapters that hold, or held, one of `held` since this one
    /// lost it: it was renamed, or made again under another name. They are
    /// no "other" adapter in the kept `nets`.
    pub heirs: Vec<String>,
}

/// The name the adapter `nic` is listed under now and its index: by its name,
/// else by the index it had `last` (renamed since).
fn listed_as(nic: &str, last: Option<&NicNets>, ifaces: &[Iface]) -> (String, Option<u32>) {
    if let Some(i) = ifaces.iter().find(|i| same_nic(&i.name, nic)) {
        return (nic.to_string(), i.index);
    }
    let Some(last) = last else {
        return (nic.to_string(), None);
    };
    let same = |i: &&Iface| last.index.is_some() && i.index == last.index;
    let listed = ifaces.iter().find(same).map(|i| i.name.clone());
    (listed.unwrap_or_else(|| last.listed.clone()), last.index)
}

/// Whether an adapter none of `named` is holds an address in `net`.
fn others_in(net: &Cidr, named: &[&str], ifaces: &[Iface]) -> bool {
    ifaces
        .iter()
        .any(|i| net.contains(i.ip) && !named.iter().any(|n| same_nic(n, &i.name)))
}

/// The refused networks of every adapter `outputs` name; `kept`: the last
/// answer. A subnet another adapter is on is never kept, unless that one took
/// over the address the named one held there. A loopback address is never a
/// network to refuse.
pub fn nic_nets(outputs: &[DanteDest], ifaces: &[Iface], kept: &[NicNets]) -> Vec<NicNets> {
    let last = |nic: &str| kept.iter().find(|k| same_nic(&k.nic, nic));
    let cards: Vec<_> = outputs
        .iter()
        .filter_map(DanteDest::nic)
        .map(|nic| (nic, listed_as(nic, last(nic), ifaces)))
        .collect();
    let named: Vec<&str> = cards.iter().map(|(_, (name, _))| name.as_str()).collect();
    cards
        .iter()
        .map(|(nic, (listed, index))| {
            let mut now = NicNets {
                nic: nic.to_string(),
                listed: listed.clone(),
                index: *index,
                nets: Vec::new(),
                shared: Vec::new(),
                held: Vec::new(),
                heirs: Vec::new(),
            };
            for i in on_nic(listed, ifaces).filter(|i| !i.ip.is_loopback()) {
                match Cidr::new(i.ip, i.prefix) {
                    Some(net) if !others_in(&net, &named, ifaces) => {
                        now.nets.push(net);
                        now.held.push(i.ip);
                    }
                    _ => now.shared.extend(Cidr::new(i.ip, 32)),
                }
            }
            if now.nets.is_empty()
                && let Some(last) = last(nic)
            {
                now.held.clone_from(&last.held);
                now.heirs.clone_from(&last.heirs);
                let took = ifaces.iter().filter(|i| last.held.contains(&i.ip));
                now.heirs.extend(took.map(|i| i.name.clone()));
                now.heirs.sort_unstable();
                now.heirs.dedup();
                let mut its = named.clone();
                its.extend(now.heirs.iter().map(String::as_str));
                now.nets.clone_from(&last.nets);
                now.nets.retain(|net| !others_in(net, &its, ifaces));
            }
            now
        })
        .collect()
}

/// The refused networks of the typed addresses beside a named adapter that
/// has no subnet of its own, now or kept (a typo, a renamed adapter, a start
/// before its first address): each as a typed address, i.e. the subnet of the
/// adapter that holds it, else the one of `last` (the last refused set) that
/// contains it, else itself; itself alone too when another adapter is on
/// that subnet.
pub fn lost_nets(
    outputs: &[DanteDest],
    ifaces: &[Iface],
    nics: &[NicNets],
    last: &[Cidr],
) -> Vec<Cidr> {
    let named: Vec<&str> = nics.iter().map(|n| n.listed.as_str()).collect();
    outputs
        .iter()
        .filter(|d| d.nic().is_some_and(|nic| !has_nets(nic, nics)))
        .filter_map(|d| d.ip.trim().parse().ok())
        .filter_map(|ip: Ipv4Addr| {
            let holder = ifaces.iter().find(|i| i.ip == ip);
            let net = match holder {
                Some(i) => Cidr::new(i.ip, i.prefix),
                None => last.iter().copied().find(|net| net.contains(ip)),
            };
            let mut its = named.clone();
            its.extend(holder.map(|i| i.name.as_str()));
            net.filter(|net| !others_in(net, &its, ifaces))
                .or_else(|| Cidr::new(ip, 32))
        })
        .collect()
}

/// Whether the adapter `nic` has a subnet of its own, now or kept.
fn has_nets(nic: &str, nics: &[NicNets]) -> bool {
    nics.iter()
        .any(|n| same_nic(&n.nic, nic) && !n.nets.is_empty())
}

/// The named adapters no read has shown: not listed now, no subnet kept.
pub fn never_seen<'a>(nics: &'a [NicNets], ifaces: &[Iface]) -> Vec<&'a str> {
    nics.iter()
        .filter(|n| n.nets.is_empty() && !ifaces.iter().any(|i| same_nic(&i.name, &n.listed)))
        .map(|n| n.nic.as_str())
        .collect()
}

/// What to refuse while a named adapter does not exist and was never seen
/// (renamed while SongPlayer did not run, a typo): any adapter may be
/// Dante's, so every address but the default route's (`route`), by itself.
pub fn all_but_lan(ifaces: &[Iface], route: Option<Ipv4Addr>) -> Vec<Cidr> {
    ifaces
        .iter()
        .map(|i| i.ip)
        .filter(|ip| !ip.is_loopback() && Some(*ip) != route)
        .filter_map(|ip| Cidr::new(ip, 32))
        .collect()
}

/// The typed addresses of the outputs that name no adapter.
pub fn typed_ips(outputs: &[DanteDest]) -> Vec<Ipv4Addr> {
    outputs
        .iter()
        .filter(|d| d.nic().is_none())
        .filter_map(|d| d.ip.trim().parse().ok())
        .collect()
}

/// Whether every Dante card is known: each typed address is held by some
/// adapter, and each named adapter holds one or is known by its kept subnet
/// (`nics`). While one is not, any address of this PC may be the Dante
/// card's new one (resolume-snv, 22.12.2026 11:48:32 CET), so nothing may
/// be guessed to be the LAN.
pub fn all_known(outputs: &[DanteDest], ifaces: &[Iface], nics: &[NicNets]) -> bool {
    typed_ips(outputs)
        .iter()
        .all(|ip| ifaces.iter().any(|i| i.ip == *ip))
        && outputs.iter().filter_map(DanteDest::nic).all(|nic| {
            let holds = |n: &NicNets| same_nic(&n.nic, nic) && !n.shared.is_empty();
            has_nets(nic, nics) || nics.iter().any(holds)
        })
}

/// The adapter an entry of `entries` newly names (against the `stored` ones)
/// although it holds the default route's address: that is the LAN's, and
/// naming it would refuse the dashboard that could undo it.
pub fn lan_nic<'a>(
    entries: &'a [DanteDest],
    stored: &[DanteDest],
    ifaces: &[Iface],
    default_route: Option<Ipv4Addr>,
) -> Option<&'a str> {
    let route = default_route?;
    let known = |nic: &str| {
        let mut names = stored.iter().filter_map(DanteDest::nic);
        names.any(|n| same_nic(n, nic))
    };
    entries
        .iter()
        .filter_map(DanteDest::nic)
        .find(|nic| !known(nic) && on_nic(nic, ifaces).any(|i| i.ip == route))
}

/// The Dante legs of the environment check: the address each output runs
/// on (every one of an adapter with several it cannot choose from), and the
/// named adapters that hold none.
pub fn legs(outputs: &[DanteDest], ifaces: &[Iface]) -> (Vec<Ipv4Addr>, Vec<String>) {
    let (mut ips, mut bare) = (typed_ips(outputs), Vec::new());
    for d in outputs {
        let Some(nic) = d.nic() else { continue };
        match pick(nic, d.ip.trim().parse().ok(), ifaces) {
            Ok(ip) => ips.push(ip),
            Err(NoPlace::ManyAddresses { .. }) => {
                ips.extend(on_nic(nic, ifaces).map(|i| i.ip));
            }
            Err(_) => bare.push(nic.to_string()),
        }
    }
    (ips, bare)
}

/// Whether a socket can be bound to `ip` now. Windows lists a new address
/// some seconds before it can be used: neither NDI nor a Dante device can
/// bind it until then. Any other failure says nothing about the address, so
/// it counts as usable.
pub(crate) fn usable(ip: Ipv4Addr) -> bool {
    !matches!(
        std::net::UdpSocket::bind((ip, 0)),
        Err(e) if e.kind() == std::io::ErrorKind::AddrNotAvailable
    )
}

/// Whether Windows knows an adapter named `nic`, with an address or not
/// (`None`: not asked, off Windows).
#[cfg_attr(test, mutants::skip)] // Windows glue: `None` off Windows by design
pub fn adapter_exists(nic: &str) -> Option<bool> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::ERROR_SUCCESS;
        use windows_sys::Win32::NetworkManagement::IpHelper::ConvertInterfaceAliasToLuid;
        use windows_sys::Win32::NetworkManagement::Ndis::NET_LUID_LH;
        let alias: Vec<u16> = nic.encode_utf16().chain(Some(0)).collect();
        let mut luid = NET_LUID_LH { Value: 0 };
        // SAFETY: `alias` is NUL-terminated UTF-16 and outlives the call,
        // which writes one `NET_LUID_LH`.
        let rc = unsafe { ConvertInterfaceAliasToLuid(alias.as_ptr(), &mut luid) };
        Some(rc == ERROR_SUCCESS)
    }
    #[cfg(not(windows))]
    {
        let _ = nic;
        None
    }
}

#[cfg(test)]
#[path = "dante_guard_leg_tests.rs"]
mod tests;
