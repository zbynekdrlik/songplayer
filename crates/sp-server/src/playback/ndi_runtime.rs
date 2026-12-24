//! #357: when NDI must bind the PC's addresses again — the pure decision of
//! the `ndi-runtime` supervisor (the owner's ROZHODNUTÉ of 18.12.2026: NDI
//! follows the network for the life of the process; design comment
//! 7845335716).
//!
//! The NDI runtime binds its mDNS and listen sockets to the addresses the PC
//! has at `NDIlib_initialize` and never looks again. A re-init (destroy +
//! initialize, with every sender, receiver and finder dropped first) binds
//! the addresses of that moment: PROVEN on a hosted Windows runner (#357,
//! run 50334437980). On 17.12.2026 resolume-snv started with only its
//! static Dante address and an APIPA one; the LAN lease came later, and
//! `SP-program` stayed on the Dante leg until a restart.
//!
//! [`Watch`] reads the PC's IPv4 addresses (a change notification or a
//! poll) and says when a re-init is due:
//!
//! - an address counts only when NDI may bind it ([`bindable`]): not
//!   loopback, link-local (APIPA), unspecified, broadcast or multicast, and
//!   in no Dante subnet — the subnets are passed at EVERY decision, so a
//!   subnet learned late still counts;
//! - due once the set has stood unchanged for [`SETTLE_MS`] AND holds a
//!   bindable address NDI never bound ([`Why::New`]), or one that was gone
//!   and came back since the init ([`Why::Back`]: its socket died with it);
//! - a loss alone does nothing (the runtime keeps the addresses it has);
//! - two re-inits stand at least [`MIN_GAP_MS`] apart; the process's own
//!   first init does not count, so a slow DHCP lease at boot gives one
//!   re-init [`SETTLE_MS`] after the lease.
//!
//! The init's read runs right before the init. An address that arrives
//! between that read and the runtime's own
//! bind gives at most one re-init too many: the next read holds it.

use std::collections::BTreeSet;
use std::net::Ipv4Addr;

use crate::dante_guard::Cidr;

/// How long the address set must stand unchanged before a re-init.
pub const SETTLE_MS: i64 = 5_000;
/// The least time between two re-inits.
pub const MIN_GAP_MS: i64 = 30_000;

/// Whether NDI may bind `ip` on this PC: never loopback, link-local
/// (APIPA), unspecified, broadcast or multicast, and never inside one of
/// the `dante` subnets (the owner's ROZHODNUTÉ 7838579692: NDI must never
/// appear on the Dante network).
pub fn bindable(ip: Ipv4Addr, dante: &[Cidr]) -> bool {
    let special = ip.is_loopback()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || ip.is_multicast();
    !special && !dante.iter().any(|net| net.contains(ip))
}

/// Why a re-init is due: the first such address, in address order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// A bindable address NDI never bound.
    New(Ipv4Addr),
    /// A bound address that was gone and came back since the init.
    Back(Ipv4Addr),
}

impl std::fmt::Display for Why {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Why::New(ip) => write!(f, "a new address {ip}"),
            Why::Back(ip) => write!(f, "the address {ip} came back"),
        }
    }
}

/// The supervisor's view of the PC's addresses since the last init.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Watch {
    /// The PC's addresses read for the last init (all of them: what the
    /// runtime bound, whatever NDI may bind).
    bound: BTreeSet<Ipv4Addr>,
    /// Bound addresses that were gone at a read since the init.
    lost: BTreeSet<Ipv4Addr>,
    /// The last read.
    current: BTreeSet<Ipv4Addr>,
    /// When the last read differed from the one before it.
    changed_at_ms: i64,
    /// When the last RE-init ran (`None`: only the process's first init).
    reinit_at_ms: Option<i64>,
}

impl Watch {
    /// The process's first init, which read `at_init` at `now_ms`.
    pub fn new(at_init: BTreeSet<Ipv4Addr>, now_ms: i64) -> Self {
        Watch {
            bound: at_init.clone(),
            lost: BTreeSet::new(),
            current: at_init,
            changed_at_ms: now_ms,
            reinit_at_ms: None,
        }
    }

    /// A read of the PC's addresses at `now_ms`.
    pub fn observe(&mut self, now: BTreeSet<Ipv4Addr>, now_ms: i64) {
        if now == self.current {
            return;
        }
        self.lost.extend(self.bound.difference(&now).copied());
        self.current = now;
        self.changed_at_ms = now_ms;
    }

    /// Whether a re-init is due at `now_ms`, with the Dante subnets of that
    /// moment.
    pub fn due(&self, dante: &[Cidr], now_ms: i64) -> Option<Why> {
        let settled = now_ms - self.changed_at_ms >= SETTLE_MS;
        let apart = self.reinit_at_ms.is_none_or(|at| now_ms - at >= MIN_GAP_MS);
        if !(settled && apart) {
            return None;
        }
        self.current
            .iter()
            .copied()
            .filter(|ip| bindable(*ip, dante))
            .find_map(|ip| {
                if !self.bound.contains(&ip) {
                    Some(Why::New(ip))
                } else if self.lost.contains(&ip) {
                    Some(Why::Back(ip))
                } else {
                    None
                }
            })
    }

    /// A re-init ran at `now_ms` with the addresses `at_init` read for it.
    pub fn reinitialized(&mut self, at_init: BTreeSet<Ipv4Addr>, now_ms: i64) {
        *self = Watch::new(at_init, now_ms);
        self.reinit_at_ms = Some(now_ms);
    }

    /// The addresses read for the last init.
    pub fn bound(&self) -> &BTreeSet<Ipv4Addr> {
        &self.bound
    }

    /// The last read.
    pub fn current(&self) -> &BTreeSet<Ipv4Addr> {
        &self.current
    }
}

// The current span as every holder sees it, and the supervisor's step.
#[path = "ndi_runtime_watch.rs"]
pub mod addresses;
#[path = "ndi_runtime_follow.rs"]
pub mod follow;
#[path = "ndi_runtime_holders.rs"]
pub mod holders;
#[path = "ndi_runtime_link.rs"]
pub mod link;
#[path = "ndi_runtime_open.rs"]
pub mod open; // #423: which library
#[path = "ndi_runtime_run.rs"]
pub mod run;
#[path = "ndi_runtime_step.rs"]
pub mod step;

#[cfg(test)]
#[path = "ndi_runtime_tests.rs"]
mod tests;
