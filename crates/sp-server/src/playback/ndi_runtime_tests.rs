//! #357: [`Watch`] and [`bindable`], pinned on the 17.12.2026 boot of
//! resolume-snv (APIPA + the static Dante address at the init, the LAN lease
//! later) and on every edge of the settle and the gap. Wired via
//! `#[cfg(test)] #[path = "ndi_runtime_tests.rs"] mod tests;`.

use std::collections::BTreeSet;
use std::net::Ipv4Addr;

use super::{MIN_GAP_MS, SETTLE_MS, Watch, Why, bindable};
use crate::dante_guard::Cidr;

const LAN: Ipv4Addr = Ipv4Addr::new(10, 77, 9, 201);
const DANTE: Ipv4Addr = Ipv4Addr::new(10, 77, 7, 107);
const APIPA: Ipv4Addr = Ipv4Addr::new(169, 254, 144, 214);
const LOOPBACK: Ipv4Addr = Ipv4Addr::LOCALHOST;

fn set(ips: &[Ipv4Addr]) -> BTreeSet<Ipv4Addr> {
    ips.iter().copied().collect()
}

fn dante() -> Vec<Cidr> {
    vec![Cidr::parse("10.77.7.0/24").expect("a cidr")]
}

#[test]
fn the_constants_are_the_design_s() {
    assert_eq!((SETTLE_MS, MIN_GAP_MS), (5_000, 30_000));
}

#[test]
fn ndi_may_bind_no_special_address_and_nothing_on_the_dante_network() {
    let dante = dante();
    for ip in [
        LOOPBACK,
        APIPA,
        Ipv4Addr::UNSPECIFIED,
        Ipv4Addr::BROADCAST,
        Ipv4Addr::new(224, 0, 0, 251),
    ] {
        assert!(!bindable(ip, &[]), "{ip} is special");
    }
    assert!(!bindable(DANTE, &dante), "inside the Dante subnet");
    assert!(bindable(DANTE, &[]), "no Dante subnet known: an address");
    // #357: the guard's set holds a Dante address alone (`/32`) until an
    // interface shows its prefix; that is the Dante network too.
    let alone = crate::dante_guard::Cidr::new(DANTE, 32).expect("a /32");
    assert!(!bindable(DANTE, &[alone]), "the Dante address alone");
    assert!(bindable(LAN, &[alone]));
    assert!(bindable(LAN, &dante));
    assert!(bindable(Ipv4Addr::new(10, 77, 6, 255), &dante), "below it");
    assert!(bindable(Ipv4Addr::new(10, 77, 8, 0), &dante), "above it");
}

/// 17.12.2026: the init saw only loopback, APIPA and the static Dante
/// address; the lease came 40 s later and Windows dropped the APIPA one.
/// Exactly one re-init, 5 s after the lease, then nothing.
#[test]
fn the_17_december_boot_gives_one_reinit_five_seconds_after_the_lease() {
    let dante = dante();
    let mut watch = Watch::new(set(&[LOOPBACK, APIPA, DANTE]), 0);
    for at in [1_000, 30_000, 39_999] {
        assert_eq!(watch.due(&dante, at), None, "{at}: nothing to bind");
    }
    let leased = set(&[LOOPBACK, DANTE, LAN]);
    watch.observe(leased.clone(), 40_000);
    assert_eq!(watch.due(&dante, 44_999), None, "still settling");
    assert_eq!(watch.due(&dante, 45_000), Some(Why::New(LAN)));
    watch.reinitialized(leased.clone(), 45_000);
    assert_eq!(watch.bound(), &leased);
    for at in [45_000, 80_000, 3_600_000] {
        assert_eq!(watch.due(&dante, at), None, "{at}: bound");
    }
}

#[test]
fn the_first_init_does_not_hold_the_first_reinit_back() {
    let mut watch = Watch::new(set(&[DANTE]), 0);
    watch.observe(set(&[DANTE, LAN]), 1_000);
    assert_eq!(watch.due(&dante(), 6_000), Some(Why::New(LAN)));
}

#[test]
fn a_loss_alone_does_nothing() {
    let mut watch = Watch::new(set(&[LAN, DANTE]), 0);
    watch.observe(set(&[DANTE]), 1_000);
    assert_eq!(watch.due(&dante(), 100_000), None);
    assert_eq!(watch.current(), &set(&[DANTE]));
}

#[test]
fn an_address_lost_and_back_is_due_again() {
    let mut watch = Watch::new(set(&[LAN]), 0);
    watch.observe(set(&[]), 1_000);
    watch.observe(set(&[LAN]), 2_000);
    assert_eq!(watch.due(&[], 6_999), None);
    assert_eq!(watch.due(&[], 7_000), Some(Why::Back(LAN)));
}

#[test]
fn a_flap_inside_the_settle_starts_it_again() {
    let other = Ipv4Addr::new(192, 168, 1, 20);
    let mut watch = Watch::new(set(&[LAN]), 0);
    watch.observe(set(&[LAN, other]), 1_000);
    watch.observe(set(&[LAN]), 3_000);
    watch.observe(set(&[LAN, other]), 4_000);
    assert_eq!(watch.due(&[], 8_999), None, "the settle runs from 4 s");
    assert_eq!(watch.due(&[], 9_000), Some(Why::New(other)));
}

#[test]
fn a_flap_that_ends_without_the_address_does_nothing() {
    let other = Ipv4Addr::new(192, 168, 1, 20);
    let mut watch = Watch::new(set(&[LAN]), 0);
    watch.observe(set(&[LAN, other]), 1_000);
    watch.observe(set(&[LAN]), 3_000);
    assert_eq!(watch.due(&[], 100_000), None);
}

#[test]
fn a_read_equal_to_the_last_does_not_restart_the_settle() {
    let mut watch = Watch::new(set(&[DANTE]), 0);
    watch.observe(set(&[DANTE, LAN]), 1_000);
    watch.observe(set(&[DANTE, LAN]), 5_000);
    assert_eq!(watch.due(&[], 6_000), Some(Why::New(LAN)));
}

#[test]
fn reinits_stand_at_least_30_s_apart() {
    let third = Ipv4Addr::new(192, 168, 1, 20);
    let mut watch = Watch::new(set(&[DANTE]), 0);
    watch.observe(set(&[DANTE, LAN]), 1_000);
    assert_eq!(watch.due(&dante(), 6_000), Some(Why::New(LAN)));
    watch.reinitialized(set(&[DANTE, LAN]), 6_000);
    watch.observe(set(&[DANTE, LAN, third]), 7_000);
    assert_eq!(watch.due(&dante(), 12_000), None, "settled, too soon");
    assert_eq!(watch.due(&dante(), 35_999), None);
    assert_eq!(watch.due(&dante(), 36_000), Some(Why::New(third)));
}

/// The Dante subnets are read at every decision: a Dante address seen
/// before its subnet was known stops counting once it is.
#[test]
fn a_dante_subnet_learned_late_counts_at_the_next_decision() {
    let mut watch = Watch::new(set(&[LAN]), 0);
    watch.observe(set(&[LAN, DANTE]), 1_000);
    assert_eq!(watch.due(&[], 6_000), Some(Why::New(DANTE)));
    assert_eq!(watch.due(&dante(), 6_000), None);
    assert_eq!(watch.due(&dante(), 600_000), None, "never");
}

/// An address that came between the init's read and the runtime's bind:
/// one re-init too many, then nothing.
#[test]
fn an_address_the_init_read_missed_gives_at_most_one_reinit() {
    let mut watch = Watch::new(set(&[DANTE]), 0);
    watch.observe(set(&[DANTE, LAN]), 10);
    assert_eq!(watch.due(&dante(), 5_010), Some(Why::New(LAN)));
    watch.reinitialized(set(&[DANTE, LAN]), 5_010);
    assert_eq!(watch.due(&dante(), 100_000), None);
}

#[test]
fn the_first_address_in_order_names_the_reason() {
    let low = Ipv4Addr::new(10, 0, 0, 3);
    let back = Ipv4Addr::new(10, 0, 0, 5);
    let high = Ipv4Addr::new(10, 0, 0, 9);
    let mut watch = Watch::new(set(&[back]), 0);
    watch.observe(set(&[]), 1_000);
    watch.observe(set(&[back, high]), 2_000);
    assert_eq!(watch.due(&[], 7_000), Some(Why::Back(back)));
    watch.observe(set(&[low, back, high]), 8_000);
    assert_eq!(watch.due(&[], 13_000), Some(Why::New(low)));
}

#[test]
fn the_reason_reads_in_words() {
    assert_eq!(Why::New(LAN).to_string(), "a new address 10.77.9.201");
    assert_eq!(
        Why::Back(LAN).to_string(),
        "the address 10.77.9.201 came back"
    );
}
