//! #346 part 2 (dstack#425, 28.11.2026: resolume-pp's `Ethernet 4`
//! RTL8156 came up at 100 Mbps half duplex after a boot, 18.9 % ping loss
//! and dsg's `rx_late` up to 31594 a minute until a manual adapter
//! restart): the negotiated link of the adapter that carries a Dante leg is
//! judged against its entry of dstack's NIC standard (`link:speed`,
//! `link:duplex`, the pinned crate's file), as dstack's own checker judges
//! it.
//!
//! The link is WMI's `MSFT_NetAdapter` row the two-network check already
//! reads (`Speed` in bits per second, `FullDuplex`), shown the way
//! `Get-NetAdapter`'s `LinkSpeed` shows it ("2.5 Gbps", "1 Gbps",
//! "100 Mbps"), which is the text the file's `expected` names. Judged only
//! on a carrier of a leg that is a physical adapter turned on and up (a
//! virtual VLAN adapter has no negotiated link of its own, and its entry
//! names none); an adapter whose entry names no link, or no entry, is not
//! judged here (the wired check names a Realtek adapter with no entry).

use sp_core::prod_env::EnvProblem;
use sp_core::prod_env::network::NetProblem;

use super::{NetworkFacts, PhysicalNic, leg_carriers};
use crate::prod_env::audio::read::wired::nic_standard::EntryValue;

/// The standard's key of the negotiated speed.
pub const LINK_SPEED: &str = "link:speed";
/// The standard's key of the negotiated duplex (`Full` or `Half`).
pub const LINK_DUPLEX: &str = "link:duplex";

/// A link speed as `Get-NetAdapter`'s `LinkSpeed` shows it: in Gbps from
/// 1 Gbps, Mbps from 1 Mbps, Kbps from 1 Kbps, else bps, with no trailing
/// zero ("2.5 Gbps", "1 Gbps", "100 Mbps").
pub fn speed_text(bps: u64) -> String {
    let (unit, scale) = match bps {
        1_000_000_000.. => ("Gbps", 1e9),
        1_000_000.. => ("Mbps", 1e6),
        1_000.. => ("Kbps", 1e3),
        _ => ("bps", 1.0),
    };
    format!("{} {unit}", bps as f64 / scale)
}

/// The duplex as dstack's checker writes it.
pub fn duplex_text(full: bool) -> &'static str {
    if full { "Full" } else { "Half" }
}

/// One carrier's link problems, in order: unread, too slow, half duplex.
fn carrier_problems(nic: &PhysicalNic, wants: &[EntryValue]) -> Vec<NetProblem> {
    let want = |key: &str| wants.iter().find(|v| v.keyword == key).map(|v| &v.want);
    let mut problems = Vec::new();
    let unread = NetProblem::UnreadableLeg {
        nic: nic.name.clone(),
    };
    if let Some(want) = want(LINK_SPEED) {
        match nic.speed {
            None => problems.push(unread.clone()),
            Some(bps) if !want.holds(&speed_text(bps)) => problems.push(NetProblem::LinkSlow {
                nic: nic.name.clone(),
                speed: speed_text(bps),
                wanted: want.expected.clone(),
            }),
            Some(_) => {}
        }
    }
    if let Some(want) = want(LINK_DUPLEX) {
        match nic.full_duplex {
            None if !problems.contains(&unread) => problems.push(unread),
            None => {}
            Some(full) if !want.holds(duplex_text(full)) => {
                problems.push(NetProblem::LinkHalfDuplex {
                    nic: nic.name.clone(),
                })
            }
            Some(_) => {}
        }
    }
    problems
}

/// The link problems of every physical adapter that carries a Dante leg
/// (`leg_carriers`), turned on and up, against the link its entry wants
/// (`wants`: the adapter's name to its entry's link values, `None` with no
/// entry). Nothing with no Dante leg.
pub fn problems(
    f: &NetworkFacts,
    wants: &dyn Fn(&str) -> Option<&'static [EntryValue]>,
) -> Vec<EnvProblem> {
    let Some(physical) = &f.physical else {
        return Vec::new();
    };
    let mut all = Vec::new();
    for carrier in leg_carriers(f) {
        let nic = physical
            .iter()
            .find(|n| n.enabled && n.up && n.name.trim().eq_ignore_ascii_case(carrier.trim()));
        if let (Some(nic), Some(wanted)) = (nic, wants(&carrier)) {
            for problem in carrier_problems(nic, wanted) {
                if !all.contains(&problem) {
                    all.push(problem);
                }
            }
        }
    }
    all.into_iter().map(EnvProblem::Network).collect()
}

#[cfg(test)]
#[path = "prod_env_network_link_tests.rs"]
mod tests;
