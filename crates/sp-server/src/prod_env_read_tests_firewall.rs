//! #255 (dstack#155): the firewall's default actions and its enabled Block
//! rules, read from the active store.

use sp_core::prod_env::FirewallProfile;
use sp_core::prod_env::firewall::FirewallDefaults;

use super::super::*;
use super::{direct, wmi};
use crate::prod_env::firewall::BlockRules;

fn profile(name: &str, inbound: Option<u32>, outbound: Option<u32>) -> FirewallRow {
    FirewallRow {
        name: name.to_string(),
        enabled: Some(1),
        default_inbound: inbound,
        default_outbound: outbound,
    }
}

fn rule(
    id: &str,
    name: Option<&str>,
    group: Option<&str>,
    display: Option<&str>,
) -> FirewallRuleRow {
    FirewallRuleRow {
        id: id.to_string(),
        display_name: name.map(str::to_string),
        rule_group: group.map(str::to_string),
        display_group: display.map(str::to_string),
    }
}

#[test]
fn each_profile_reads_its_own_default_actions() {
    let rows = vec![
        profile("Domain", Some(2), Some(2)),
        profile(" PRIVATE ", Some(4), Some(2)),
        profile("Public", Some(2), None),
    ];
    assert_eq!(
        active_defaults(&rows, FirewallProfile::Domain),
        Some(FirewallDefaults {
            inbound: 2,
            outbound: 2
        })
    );
    assert_eq!(
        active_defaults(&rows, FirewallProfile::Private),
        Some(FirewallDefaults {
            inbound: 4,
            outbound: 2
        })
    );
    // A row without both values, or no row: not read.
    assert_eq!(active_defaults(&rows, FirewallProfile::Public), None);
    assert_eq!(active_defaults(&rows[..1], FirewallProfile::Public), None);
    let no_inbound = vec![profile("Domain", None, Some(2))];
    assert_eq!(active_defaults(&no_inbound, FirewallProfile::Domain), None);
}

#[test]
fn the_groups_block_rules_are_counted_and_the_rest_named() {
    let read = Ok(WmiRead {
        firewall_rules: Ok(vec![
            // #322: a rule of the old group `dstack155` is outside the group,
            // by either name.
            rule("{1}", Some("dstack155 obs in"), Some("dstack155"), None),
            rule("{2}", Some("dstack155 obs out"), None, Some("dstack155")),
            rule("{3}", Some("Block X"), Some("Other"), Some("Other")),
            rule("{4}", None, None, None),
            rule("{5}", None, Some("dstack155"), Some("dstack155")),
            // dstack's generic group, as `dante-leg.ps1` creates it.
            rule(
                "{6}",
                Some("dstack Dante leg: TCP in"),
                Some("dstack Dante leg"),
                Some("dstack Dante leg"),
            ),
            rule(
                "{7}",
                Some("dstack Dante leg: TCP out"),
                None,
                Some("DSTACK DANTE LEG"),
            ),
            rule("{8}", None, Some(" dstack Dante leg "), Some("Other")),
            // #409: dstack's second group, as read on resolume-snv 17.12.2026.
            rule(
                "{9}",
                Some("dstack NDI off the Dante leg: Arena mDNS out"),
                Some("dstack NDI off the Dante leg"),
                Some("dstack NDI off the Dante leg"),
            ),
            rule(
                "{10}",
                Some("dstack NDI off the Dante leg: Arena mDNS in"),
                None,
                Some("dstack NDI off the Dante leg"),
            ),
            // #357: the mDNS hub's group (dstack#612), by either field.
            rule(
                "{11}",
                Some("dstack Dante leg mDNS hub: UDP out to 5353"),
                Some("dstack Dante leg mDNS hub"),
                None,
            ),
            rule("{12}", None, None, Some("dstack Dante leg mDNS hub")),
        ]),
        ..wmi()
    });
    let outside: Vec<String> = [
        "dstack155 obs in",
        "dstack155 obs out",
        "Block X",
        "{4}",
        "{5}",
    ]
    .map(str::to_string)
    .to_vec();
    // The group's by name (`DisplayName`, else `InstanceID`).
    let in_group: Vec<String> = [
        "dstack Dante leg: TCP in",
        "dstack Dante leg: TCP out",
        "{8}",
    ]
    .map(str::to_string)
    .to_vec();
    let ndi_off_leg: Vec<String> = [
        "dstack NDI off the Dante leg: Arena mDNS out",
        "dstack NDI off the Dante leg: Arena mDNS in",
    ]
    .map(str::to_string)
    .to_vec();
    let hub: Vec<String> = ["dstack Dante leg mDNS hub: UDP out to 5353", "{12}"]
        .map(str::to_string)
        .to_vec();
    assert_eq!(
        block_rules(&read),
        Ok(BlockRules {
            dante_leg: in_group.clone(),
            side: [ndi_off_leg.clone(), hub.clone()],
            outside: outside.clone(),
        })
    );
    assert_eq!(
        facts_from(&direct(), &read).firewall_rules,
        Some(BlockRules {
            dante_leg: in_group,
            side: [ndi_off_leg, hub],
            outside,
        })
    );
}

#[test]
fn block_rules_that_cannot_be_read_say_why() {
    let refused = Ok(WmiRead {
        firewall_rules: Err(0x8004_1017_u32 as i32),
        ..wmi()
    });
    let why = "the firewall's enabled block rules could not be read (0x80041017)";
    assert_eq!(block_rules(&refused), Err(why.to_string()));
    let facts = facts_from(&direct(), &refused);
    assert_eq!(facts.firewall_rules, None);
    assert_eq!(facts.read_errors, [why]);
    let timed_out = "the WMI check did not finish within 30s".to_string();
    assert_eq!(block_rules(&Err(timed_out.clone())), Err(timed_out));
}

/// The default actions come from the active store only: with it unread
/// (the registry decides the profiles) they are not read.
#[test]
fn the_defaults_are_taken_from_the_active_store_only() {
    let read = Ok(WmiRead {
        firewall: Ok(vec![
            profile("Domain", Some(2), Some(2)),
            profile("Private", Some(2), Some(2)),
            profile("Public", Some(4), Some(2)),
        ]),
        ..wmi()
    });
    let allow = FirewallDefaults {
        inbound: 2,
        outbound: 2,
    };
    let block = FirewallDefaults {
        inbound: 4,
        outbound: 2,
    };
    let facts = facts_from(&direct(), &read);
    assert_eq!(facts.firewall, [Some(true); 3]);
    assert_eq!(
        facts.firewall_defaults,
        [Some(allow), Some(allow), Some(block)]
    );
    let refused = Ok(WmiRead {
        firewall: Err(0x8007_0005_u32 as i32),
        ..wmi()
    });
    assert_eq!(facts_from(&direct(), &refused).firewall_defaults, [None; 3]);
    let timed_out = Err("the WMI check did not finish within 30s".to_string());
    assert_eq!(
        facts_from(&direct(), &timed_out).firewall_defaults,
        [None; 3]
    );
}

/// #448: on songs-snv Windows itself blocked Companion Satellite on networks
/// of the kind Public, and dasio keeps the rules: they cut no one else off.
#[test]
fn windows_own_rules_for_companion_satellite_are_no_foreign_ones() {
    let read = Ok(WmiRead {
        firewall_rules: Ok(vec![
            rule("{1}", Some("Companion Satellite"), None, None),
            rule("{2}", Some(" companion satellite "), None, None),
            rule("{3}", Some("Companion Satellite 2"), None, None),
        ]),
        ..wmi()
    });
    let rules = block_rules(&read).unwrap();
    assert_eq!(rules.outside, ["Companion Satellite 2"]);
}
