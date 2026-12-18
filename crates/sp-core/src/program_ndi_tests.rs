//! #357: the NDI listing's HealthBar segment.

use super::{NOT_DISCOVERABLE, ON_DANTE_NETWORK, label};
use crate::health::HealthTone;

#[test]
fn a_dante_listing_is_a_red_segment_naming_the_dante_network() {
    let (tone, text, tip) = label(Some(ON_DANTE_NETWORK)).unwrap();
    assert_eq!(tone, HealthTone::Error);
    assert_eq!(text, "NDI: SP-program na sieti Dante");
    assert!(
        tip.starts_with("SP-program je ohlásený na sieti Dante."),
        "{tip}"
    );
}

#[test]
fn a_source_listed_nowhere_is_a_red_segment_too() {
    let (tone, text, tip) = label(Some(NOT_DISCOVERABLE)).unwrap();
    assert_eq!(tone, HealthTone::Error);
    assert_eq!(text, "NDI: SP-program v sieti nevidno");
    assert_eq!(
        tip,
        "SP-program nie je v sieti ohlásený, žiadny prijímač ho nenájde."
    );
}

#[test]
fn every_other_state_shows_nothing() {
    for state in [
        None,
        Some("discoverable"),
        Some("starting"),
        Some("unavailable"),
        Some("stale"),
        Some("something new"),
        Some(""),
    ] {
        assert_eq!(label(state), None, "{state:?}");
    }
}

#[test]
fn the_states_are_the_servers_names() {
    assert_eq!(ON_DANTE_NETWORK, "on_dante_network");
    assert_eq!(NOT_DISCOVERABLE, "not_discoverable");
}
