//! #357: the HealthBar segment for SP-program's NDI listing.
//!
//! The owner's rule: NDI must never appear on the Dante network. sp-server
//! reads SP-program's own listing (`playback/ndi_discover.rs`) and names its
//! state on `GET /api/v1/program` (`ndi.discoverable.state`). The dashboard
//! shows a red segment while that state is a fault, and nothing otherwise.
//!
//! - `on_dante_network`: SP-program is listed at an address in a Dante
//!   subnet. A LAN receiver may pick it and get no picture (Besiedka,
//!   17.–18.12.2026).
//! - `not_discoverable`: SP-program is listed nowhere. No receiver finds it.
//!
//! Every other state (`discoverable`, `starting`, `unavailable`, `stale`,
//! an unknown one) shows nothing: the post-deploy gate judges those.

use crate::health::HealthTone;

/// The state sp-server names for a listing inside a Dante subnet.
pub const ON_DANTE_NETWORK: &str = "on_dante_network";
/// The state sp-server names for a source listed nowhere.
pub const NOT_DISCOVERABLE: &str = "not_discoverable";

/// The segment for `ndi.discoverable.state`: tone, text and tooltip, or
/// `None` while the state is no fault.
pub fn label(state: Option<&str>) -> Option<(HealthTone, String, String)> {
    let (text, tip) = match state? {
        ON_DANTE_NETWORK => (
            "NDI: SP-program na sieti Dante",
            "SP-program je ohlásený na sieti Dante. NDI tam nesmie byť nikdy: \
             prijímač v bežnej sieti si môže vybrať adresu na sieti Dante a \
             nedostane obraz.",
        ),
        NOT_DISCOVERABLE => (
            "NDI: SP-program v sieti nevidno",
            "SP-program nie je v sieti ohlásený, žiadny prijímač ho nenájde.",
        ),
        _ => return None,
    };
    Some((HealthTone::Error, text.to_string(), tip.to_string()))
}

#[cfg(test)]
#[path = "program_ndi_tests.rs"]
mod tests;
