//! #357: the address watch that asks the `ndi-runtime` supervisor for a
//! re-init when NDI must bind the PC's addresses again (the owner's
//! ROZHODNUTÉ of 18.12.2026: NDI follows the network for the life of the
//! process). The decision is [`Watch`](super::Watch); this is its loop.
//!
//! Every [`WATCH_POLL`] it reads the PC's IPv4 addresses (`if-addrs`, the
//! read `dante_guard` uses):
//!
//! - once the supervisor published a span it has not seen (its status
//!   `epoch`), the [`Watch`] starts on the addresses the supervisor read
//!   right BEFORE that span (its status `bound`), never on this later read:
//!   on 22.12.2026 a lease came between the two, counted as bound, and
//!   `SP-program` stayed announced at an APIPA address;
//! - the read is [`Watch::observe`]d, and when [`Watch::due`] (with the
//!   Dante subnets of that moment) one request goes to the supervisor,
//!   naming why. No second request until the supervisor published again.
//!
//! A 1 s poll instead of the design's change notification + 30 s poll: the
//! 5 s settle sets the latency anyway, one read costs well under a
//! millisecond, and it needs no Windows glue (comment on #357).

use std::collections::BTreeSet;
use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

use tracing::{info, warn};

use super::Watch;
use super::run::RuntimeControl;
use crate::dante_guard::Cidr;

/// How often the PC's addresses are read.
pub const WATCH_POLL: Duration = Duration::from_secs(1);

/// The watch's own state between reads.
#[derive(Debug, Default)]
pub struct AddressWatch {
    watch: Option<Watch>,
    /// The supervisor's epoch the watch last started on.
    seen_epoch: u64,
    /// A request was sent and the supervisor has not published since.
    asked: bool,
    /// Requests sent since the start.
    pub requests: u64,
}

impl AddressWatch {
    /// One read: `addrs` at `now_ms`, the supervisor's `control`, the Dante
    /// subnets now. Returns the reason when it asked for a re-init.
    pub fn step(
        &mut self,
        addrs: BTreeSet<Ipv4Addr>,
        now_ms: i64,
        control: &RuntimeControl,
        dante: &[Cidr],
    ) -> Option<String> {
        let status = control.status();
        if status.state == "running" && status.epoch != self.seen_epoch {
            self.seen_epoch = status.epoch;
            self.asked = false;
            let bound: BTreeSet<Ipv4Addr> = status.bound.into_iter().collect();
            match self.watch.as_mut() {
                Some(watch) => watch.reinitialized(bound, now_ms),
                None => self.watch = Some(Watch::new(bound, now_ms)),
            }
        }
        let watch = self.watch.as_mut()?;
        watch.observe(addrs, now_ms);
        if self.asked {
            return None;
        }
        let why = watch.due(dante, now_ms)?.to_string();
        if !control.request(&why) {
            return None;
        }
        self.asked = true;
        self.requests += 1;
        Some(why)
    }
}

/// The watch's loop until `wait` says stop: a read every [`WATCH_POLL`].
pub fn run_watch(
    control: &RuntimeControl,
    mut read: impl FnMut() -> Option<BTreeSet<Ipv4Addr>>,
    mut dante: impl FnMut() -> Vec<Cidr>,
    mut now_ms: impl FnMut() -> i64,
    mut wait: impl FnMut(Duration) -> bool,
) -> AddressWatch {
    let mut state = AddressWatch::default();
    while wait(WATCH_POLL) {
        let Some(addrs) = read() else {
            continue; // an unreadable list: the next read decides
        };
        if let Some(why) = state.step(addrs, now_ms(), control, &dante()) {
            info!(reason = %why, "ndi runtime: the PC's addresses changed — a re-init is asked (#357)");
        }
    }
    state
}

/// Whether a socket can be bound to `ip` now. Windows lists a new address
/// some seconds before it can be used; NDI cannot bind it until then. Any
/// other failure says nothing about the address, so it counts as usable.
pub(crate) fn usable(ip: Ipv4Addr) -> bool {
    !matches!(
        std::net::UdpSocket::bind((ip, 0)),
        Err(e) if e.kind() == std::io::ErrorKind::AddrNotAvailable
    )
}

/// The PC's IPv4 addresses a socket can be bound to now (every interface;
/// [`Watch`] judges which NDI may bind). `None` when the list cannot be read.
#[cfg_attr(test, mutants::skip)] // the OS's interface list
pub fn read_addresses() -> Option<BTreeSet<Ipv4Addr>> {
    match if_addrs::get_if_addrs() {
        Ok(list) => Some(
            list.into_iter()
                .filter_map(|i| match i.addr {
                    if_addrs::IfAddr::V4(v4) => Some(v4.ip),
                    if_addrs::IfAddr::V6(_) => None,
                })
                .filter(|ip| usable(*ip))
                .collect(),
        ),
        Err(e) => {
            warn!(%e, "ndi runtime: listing the PC's addresses failed (#357)");
            None
        }
    }
}

/// The Dante subnets of this moment, from a read of the addresses newer than
/// [`read_addresses`]' (#382: a named adapter's new address is Dante's from
/// its first read on, never a new address for NDI).
#[cfg_attr(test, mutants::skip)] // the OS's interface list
fn dante_now() -> Vec<Cidr> {
    crate::dante_guard::current().map_or_else(
        || crate::dante_guard::global().subnets(),
        |view| view.refused,
    )
}

/// Start the `ndi-address-watch` thread over the supervisor's `control`.
#[cfg_attr(test, mutants::skip)] // a thread over the OS reads
pub fn spawn_watch(shared: std::sync::Arc<super::run::NdiShared>) {
    let spawned = std::thread::Builder::new()
        .name("ndi-address-watch".into())
        .spawn(move || {
            let origin = Instant::now();
            run_watch(
                &shared.control,
                read_addresses,
                dante_now,
                || i64::try_from(origin.elapsed().as_millis()).unwrap_or(i64::MAX),
                |d| shared.control.sleep(d),
            );
        });
    if let Err(e) = spawned {
        warn!(%e, "ndi runtime: spawning the address watch failed — NDI follows no address change (#357)");
    }
}

#[cfg(test)]
#[path = "ndi_runtime_watch_tests.rs"]
mod tests;
