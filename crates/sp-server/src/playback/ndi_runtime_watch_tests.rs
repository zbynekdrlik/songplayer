//! #357: the address watch over a scripted address list and a real
//! `RuntimeControl` whose status the tests set as the supervisor would.
//! The 17.12.2026 boot: only the Dante address and an APIPA one at the
//! first span, the LAN lease later: one request 5 s after the lease, none
//! again until the supervisor published, none for the Dante leg.

use std::collections::BTreeSet;
use std::net::Ipv4Addr;
use std::time::Duration;

use super::{AddressWatch, WATCH_POLL, run_watch, usable};
use crate::dante_guard::Cidr;
use crate::playback::ndi_runtime::run::RuntimeControl;

const DANTE: Ipv4Addr = Ipv4Addr::new(10, 77, 7, 107);
const APIPA: Ipv4Addr = Ipv4Addr::new(169, 254, 144, 214);
const LAN: Ipv4Addr = Ipv4Addr::new(10, 77, 9, 201);

fn set(ips: &[Ipv4Addr]) -> BTreeSet<Ipv4Addr> {
    ips.iter().copied().collect()
}

fn dante() -> Vec<Cidr> {
    vec![Cidr::parse("10.77.7.0/24").expect("a cidr")]
}

/// The supervisor published `epoch`, a span started on `bound`.
fn published(control: &RuntimeControl, epoch: u64, bound: &[Ipv4Addr]) {
    control.update(|s| {
        s.state = "running";
        s.epoch = epoch;
        s.bound = bound.to_vec();
    });
}

#[test]
fn nothing_is_judged_before_the_first_span() {
    let control = RuntimeControl::new();
    let mut w = AddressWatch::default();
    assert_eq!(w.step(set(&[LAN]), 0, &control, &dante()), None);
    assert_eq!(w.step(set(&[LAN]), 60_000, &control, &dante()), None);
    assert!(w.watch.is_none());
    assert_eq!(w.requests, 0);
}

#[test]
fn the_17_december_boot_asks_once_five_seconds_after_the_lease() {
    let control = RuntimeControl::new();
    let mut w = AddressWatch::default();
    published(&control, 2, &[DANTE, APIPA]);
    assert_eq!(
        w.step(set(&[DANTE, APIPA]), 0, &control, &dante()),
        None,
        "the init's read"
    );
    assert_eq!(
        control.status().bound,
        vec![DANTE, APIPA],
        "what the span could bind"
    );
    assert_eq!(
        w.step(set(&[DANTE, APIPA]), 1_000, &control, &dante()),
        None
    );
    assert_eq!(
        w.step(set(&[DANTE, LAN]), 10_000, &control, &dante()),
        None,
        "the lease"
    );
    assert_eq!(
        w.step(set(&[DANTE, LAN]), 14_999, &control, &dante()),
        None,
        "settling"
    );
    assert_eq!(
        w.step(set(&[DANTE, LAN]), 15_000, &control, &dante()),
        Some("a new address 10.77.9.201".to_string())
    );
    assert_eq!(w.requests, 1);
    assert_eq!(
        control.wait_request().as_deref(),
        Some("a new address 10.77.9.201")
    );
    for t in [16_000, 20_000, 40_000] {
        assert_eq!(
            w.step(set(&[DANTE, LAN]), t, &control, &dante()),
            None,
            "no second request before the supervisor published"
        );
    }
    published(&control, 4, &[DANTE, LAN]);
    assert_eq!(
        w.step(set(&[DANTE, LAN]), 41_000, &control, &dante()),
        None,
        "the re-init's read"
    );
    assert_eq!(control.status().bound, vec![DANTE, LAN]);
    for t in [50_000, 100_000] {
        assert_eq!(
            w.step(set(&[DANTE, LAN]), t, &control, &dante()),
            None,
            "bound now"
        );
    }
    assert_eq!(w.requests, 1);
    // A second new address after the re-init is asked again.
    let second = Ipv4Addr::new(10, 77, 9, 202);
    w.step(set(&[DANTE, LAN, second]), 110_000, &control, &dante());
    assert_eq!(
        w.step(set(&[DANTE, LAN, second]), 115_000, &control, &dante()),
        Some("a new address 10.77.9.202".to_string())
    );
    assert_eq!(w.requests, 2);
}

#[test]
fn a_dante_address_never_asks() {
    let control = RuntimeControl::new();
    let mut w = AddressWatch::default();
    published(&control, 2, &[LAN]);
    w.step(set(&[LAN]), 0, &control, &dante());
    w.step(set(&[LAN, DANTE]), 1_000, &control, &dante());
    assert_eq!(w.step(set(&[LAN, DANTE]), 60_000, &control, &dante()), None);
    assert_eq!(w.requests, 0);
}

#[test]
fn a_stopped_supervisor_takes_no_request_and_the_watch_asks_again_later() {
    let control = RuntimeControl::new();
    let mut w = AddressWatch::default();
    published(&control, 2, &[DANTE]);
    w.step(set(&[DANTE]), 0, &control, &dante());
    w.step(set(&[DANTE, LAN]), 1_000, &control, &dante());
    control.stop();
    assert_eq!(w.step(set(&[DANTE, LAN]), 10_000, &control, &dante()), None);
    assert_eq!(w.requests, 0, "a refused request is not counted");
    assert!(!w.asked, "nothing asked: the next read may ask");
}

#[test]
fn the_loop_reads_every_poll_until_the_stop_and_skips_an_unreadable_list() {
    let control = RuntimeControl::new();
    published(&control, 2, &[DANTE]);
    let reads = [
        Some(set(&[DANTE])),
        None,
        Some(set(&[DANTE, LAN])),
        Some(set(&[DANTE, LAN])),
        Some(set(&[DANTE, LAN])),
    ];
    let mut next = reads.into_iter();
    let mut t = 0;
    let mut waits = Vec::new();
    let state = run_watch(
        &control,
        || next.next().unwrap_or(None),
        dante,
        || {
            t += 3_000;
            t
        },
        |d| {
            waits.push(d);
            waits.len() <= 5
        },
    );
    assert_eq!(
        waits,
        vec![WATCH_POLL; 6],
        "one wait per read, then the stop"
    );
    assert_eq!(state.requests, 1, "the lease at 6 s, asked at 12 s");
    assert_eq!(
        control.wait_request().as_deref(),
        Some("a new address 10.77.9.201")
    );
    assert_eq!(WATCH_POLL, Duration::from_secs(1));
}

/// 22.12.2026, resolume-snv after a reboot: the span started on the Dante
/// address and an APIPA one, the LAN lease came before the watch's first
/// read of that span. It counted as bound, and `SP-program` stayed
/// announced at 169.254.102.166.
#[test]
fn a_lease_between_the_span_s_start_and_the_first_read_is_asked_for() {
    let control = RuntimeControl::new();
    let mut w = AddressWatch::default();
    published(&control, 2, &[DANTE, APIPA]);
    assert_eq!(w.step(set(&[DANTE, LAN]), 1_000, &control, &dante()), None);
    assert_eq!(
        control.status().bound,
        vec![DANTE, APIPA],
        "what the span was started on, not what the PC holds now"
    );
    assert_eq!(w.step(set(&[DANTE, LAN]), 5_999, &control, &dante()), None);
    assert_eq!(
        w.step(set(&[DANTE, LAN]), 6_000, &control, &dante()),
        Some("a new address 10.77.9.201".to_string())
    );
    // The same after a re-init.
    published(&control, 4, &[DANTE]);
    assert_eq!(w.step(set(&[DANTE, LAN]), 40_000, &control, &dante()), None);
    assert_eq!(
        w.step(set(&[DANTE, LAN]), 70_000, &control, &dante()),
        Some("a new address 10.77.9.201".to_string())
    );
    assert_eq!(w.requests, 2);
}

#[test]
fn an_address_this_pc_cannot_bind_is_not_usable() {
    assert!(usable(Ipv4Addr::LOCALHOST));
    // TEST-NET-3: no interface holds it.
    assert!(!usable(Ipv4Addr::new(203, 0, 113, 7)));
}
