//! #317: the choice of the clocks.

use super::{graphics_clock, memory_clock};

/// A card like SNV's: 2100 MHz down to 210 in steps of 15.
fn steps_of_15() -> Vec<u32> {
    (14..=140).rev().map(|step| step * 15).collect()
}

#[test]
fn the_memory_is_held_at_its_highest_supported_clock() {
    assert_eq!(memory_clock(&[9501, 9251, 5001, 810, 405]), Some(9501));
    assert_eq!(memory_clock(&[405, 9501, 810]), Some(9501), "any order");
}

#[test]
fn the_graphics_clock_is_85_percent_of_the_maximum() {
    assert_eq!(graphics_clock(2100, &steps_of_15()), Some(1785));
    // A laptop card: 85 % of 1740 is 1479.
    assert_eq!(
        graphics_clock(1740, &[1740, 1500, 1485, 1470, 210]),
        Some(1485)
    );
}

#[test]
fn a_maximum_whose_85_percent_is_not_listed_takes_the_nearest_clock() {
    // 85 % of 2100 is 1785: 1800 is 15 MHz away, 1755 is 30.
    assert_eq!(graphics_clock(2100, &[2100, 1800, 1755, 210]), Some(1800));
    assert_eq!(graphics_clock(2100, &[2100, 1830, 1770, 210]), Some(1770));
}

/// Two equally near clocks: the higher one, whatever the list's order.
#[test]
fn a_tie_takes_the_higher_clock() {
    assert_eq!(graphics_clock(2100, &[1800, 1770]), Some(1800));
    assert_eq!(graphics_clock(2100, &[1770, 1800]), Some(1800));
}

/// 85 % of 2110 is 1793.5: rounded either way it would tie with or lose to
/// the wrong neighbour.
#[test]
fn the_percentage_is_never_rounded() {
    assert_eq!(graphics_clock(2110, &[1794, 1792]), Some(1794));
    assert_eq!(graphics_clock(2110, &[1795, 1792]), Some(1795), "a tie");
    assert_eq!(graphics_clock(2110, &[1796, 1792]), Some(1792));
}

/// A clock the card does not report is never set.
#[test]
fn an_empty_list_chooses_nothing() {
    assert_eq!(memory_clock(&[]), None);
    assert_eq!(graphics_clock(2100, &[]), None);
}
