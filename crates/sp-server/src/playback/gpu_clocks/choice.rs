//! #317: which clocks the card is held at (pure).
//!
//! Only a clock the card itself reports as supported is ever set: an empty
//! list chooses nothing, and that clock is not touched.

use std::cmp::Reverse;

/// The graphics clock aimed at, in percent of the card's maximum: high enough
/// for the composition and the decode, under the clocks a card boosts to and
/// falls from with its temperature (SNV's proof ran at 1800 of 2100 MHz).
pub const GRAPHICS_PERCENT: u64 = 60;

/// The memory clock held: the highest one the card supports; `None` when it
/// lists none.
pub fn memory_clock(supported: &[u32]) -> Option<u32> {
    supported.iter().copied().max()
}

/// The graphics clock held: of `supported` (at the held memory clock), the
/// one nearest to [`GRAPHICS_PERCENT`] of the card's maximum `max_mhz`, the
/// higher of two equally near; `None` when the card lists none.
pub fn graphics_clock(max_mhz: u32, supported: &[u32]) -> Option<u32> {
    // In hundredths of a MHz: no rounding decides between two clocks.
    let wanted = u64::from(max_mhz) * GRAPHICS_PERCENT;
    let off = |mhz: u32| (u64::from(mhz) * 100).abs_diff(wanted);
    supported
        .iter()
        .copied()
        .min_by_key(|&mhz| (off(mhz), Reverse(mhz)))
}

#[cfg(test)]
#[path = "choice_tests.rs"]
mod tests;
