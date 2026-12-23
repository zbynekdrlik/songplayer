//! #255 (dstack#155), #322 (dstack#264): the firewall's codes and Slovak
//! texts, its default actions, its group, its mode on the wire.

use super::super::firewall::{
    ACTION_ALLOW, ACTION_BLOCK, ACTION_NOT_CONFIGURED, DANTE_LEG_GROUP, DANTE_LEG_RULE_NAMES,
    DANTE_LEG_RULE_NAMES_BEFORE_0_6_295, FirewallDefaults, FirewallMode, MDNS_HUB, NDI_OFF_LEG,
    RuleHome, SIDE_GROUPS, action_sk, names_sk, rule_home,
};
use super::super::{EnvProblem, FirewallProfile, Unreadable};

fn defaults(inbound: u32, outbound: u32) -> FirewallDefaults {
    FirewallDefaults { inbound, outbound }
}

/// Every firewall problem of the two-network standard, one of each kind.
fn every_firewall_problem() -> Vec<EnvProblem> {
    vec![
        EnvProblem::FirewallOff(FirewallProfile::Domain),
        EnvProblem::FirewallOff(FirewallProfile::Public),
        EnvProblem::FirewallDefaultBlock {
            profile: FirewallProfile::Private,
            defaults: defaults(4, 2),
        },
        EnvProblem::FirewallDefaultBlock {
            profile: FirewallProfile::Public,
            defaults: defaults(0, 7),
        },
        EnvProblem::FirewallBlockOutsideGroup(vec!["Block X".to_string()]),
        EnvProblem::FirewallGroupIncomplete {
            missing: vec!["dstack Dante leg: TCP in".to_string()],
            unexpected: vec!["Block Y".to_string(), "Block Z".to_string()],
        },
        EnvProblem::Unreadable(Unreadable::FirewallDefaults(FirewallProfile::Private)),
        EnvProblem::Unreadable(Unreadable::FirewallRules),
        EnvProblem::FirewallOffWithDanteLeg,
        EnvProblem::FirewallSideGroupIncomplete {
            group: "dstack NDI off the Dante leg".to_string(),
            missing: vec!["dstack NDI off the Dante leg: Arena mDNS in".to_string()],
            unexpected: vec!["Block Z".to_string()],
        },
    ]
}

#[test]
fn the_standards_values_are_dstacks() {
    assert_eq!(DANTE_LEG_GROUP, "dstack Dante leg");
    assert_eq!(DANTE_LEG_RULE_NAMES.len(), 12);
    assert_eq!(DANTE_LEG_RULE_NAMES_BEFORE_0_6_295.len(), 10);
    assert_eq!(
        (ACTION_NOT_CONFIGURED, ACTION_ALLOW, ACTION_BLOCK),
        (0, 2, 4)
    );
}

#[test]
fn every_firewall_problem_has_its_stable_code() {
    let codes: Vec<String> = every_firewall_problem()
        .iter()
        .map(EnvProblem::code)
        .collect();
    assert_eq!(
        codes,
        [
            "firewall_off:domain",
            "firewall_off:public",
            "firewall_default_block:private",
            "firewall_default_block:public",
            "firewall_block_outside_group",
            "firewall_group_incomplete",
            "unreadable:firewall_defaults:private",
            "unreadable:firewall_rules",
            "firewall_off_with_dante_leg",
            "firewall_side_group_incomplete",
        ]
    );
}

#[test]
fn every_firewall_problem_reads_in_slovak() {
    let texts: Vec<String> = every_firewall_problem()
        .iter()
        .map(EnvProblem::text_sk)
        .collect();
    assert_eq!(
        texts,
        [
            "brána firewall je vypnutá (doménový profil), hoci štandard dstack je nastavený — \
             má byť zapnutá vo všetkých profiloch",
            "brána firewall je vypnutá (verejný profil), hoci štandard dstack je nastavený — \
             má byť zapnutá vo všetkých profiloch",
            "brána firewall (súkromný profil): predvolená akcia má byť povoliť (prichádzajúce: \
             blokovať, odchádzajúce: povoliť)",
            "brána firewall (verejný profil): predvolená akcia má byť povoliť (prichádzajúce: \
             nenastavené, odchádzajúce: hodnota 7)",
            "brána firewall má zapnuté blokovacie pravidlá mimo skupiny dstack („dstack Dante \
             leg“): „Block X“",
            "skupina pravidiel „dstack Dante leg“ nemá pravidlá, aké vytvára skript dstack \
             dante-leg.ps1; chýbajúce pravidlá: „dstack Dante leg: TCP in“; pravidlá navyše: \
             „Block Y“, „Block Z“",
            "predvolené akcie brány firewall (súkromný profil) sa nepodarilo zistiť",
            "blokovacie pravidlá brány firewall sa nepodarilo zistiť",
            "brána firewall je vypnutá a sieť Dante nie je filtrovaná — zapni ju podľa \
             štandardu dstack: všetky profily zapnuté, predvolená akcia povoliť (prichádzajúce \
             aj odchádzajúce), skupina pravidiel „dstack Dante leg“",
            "skupina pravidiel „dstack NDI off the Dante leg“ nemá presne pravidlá, aké určil \
             dstack (žiadne alebo všetky); chýbajúce pravidlá: „dstack NDI off the Dante leg: \
             Arena mDNS in“; pravidlá navyše: „Block Z“",
        ]
    );
}

#[test]
fn only_allow_both_ways_is_allow() {
    assert!(defaults(2, 2).allow());
    assert!(!defaults(4, 2).allow());
    assert!(!defaults(2, 4).allow());
    assert!(!defaults(0, 2).allow());
    assert!(!defaults(2, 0).allow());
}

#[test]
fn a_default_action_reads_in_slovak() {
    assert_eq!(action_sk(2), "povoliť");
    assert_eq!(action_sk(4), "blokovať");
    assert_eq!(action_sk(0), "nenastavené");
    assert_eq!(action_sk(3), "hodnota 3");
}

#[test]
fn rule_names_are_listed_up_to_five_then_counted() {
    let names = |n: usize| -> Vec<String> { (1..=n).map(|i| format!("R{i}")).collect() };
    assert_eq!(names_sk(&names(1)), "„R1“");
    assert_eq!(names_sk(&names(5)), "„R1“, „R2“, „R3“, „R4“, „R5“");
    assert_eq!(
        names_sk(&names(6)),
        "„R1“, „R2“, „R3“, „R4“, „R5“ a ďalšie 1"
    );
    assert_eq!(
        names_sk(&names(8)),
        "„R1“, „R2“, „R3“, „R4“, „R5“ a ďalšie 3"
    );
}

#[test]
fn the_mode_is_named_on_the_wire() {
    for (mode, text) in [
        (FirewallMode::Off, "off"),
        (FirewallMode::DanteLeg, "dante_leg"),
        (FirewallMode::Other, "other"),
    ] {
        let json = serde_json::to_value(mode).unwrap();
        assert_eq!(json, serde_json::json!(text));
        assert_eq!(serde_json::from_value::<FirewallMode>(json).unwrap(), mode);
    }
    // #322: the per-box standard's mode is gone from the wire.
    assert!(serde_json::from_value::<FirewallMode>(serde_json::json!("dstack155")).is_err());
}

/// An older server's status (no mode, no defaults, no rules) reads as not
/// read.
#[test]
fn an_older_firewall_status_reads_the_new_facts_as_not_read() {
    let old: super::super::FirewallState = serde_json::from_value(
        serde_json::json!({"domain": false, "private": false, "public": false}),
    )
    .unwrap();
    assert_eq!(old.mode, None);
    assert_eq!(old.defaults, [None; 3]);
    assert_eq!(old.dante_leg_group_rules, None);
    assert_eq!(old.block_rules_outside_group, None);
}

/// #322: a rule is the group's by its `RuleGroup` or its `DisplayGroup`,
/// trimmed, ASCII case ignored; anything else is not, the old per-box group
/// `dstack155` included.
#[test]
fn a_rule_belongs_to_the_group_by_either_name() {
    use RuleHome::{DanteLeg, Outside};
    for (rule, display, want) in [
        (Some("dstack Dante leg"), Some("dstack Dante leg"), DanteLeg),
        (None, Some(" DSTACK dante LEG"), DanteLeg),
        (Some("dstack Dante leg"), None, DanteLeg),
        (Some("other"), Some("dstack Dante leg"), DanteLeg),
        (Some(" dstack Dante leg "), Some("other"), DanteLeg),
        (Some("dstack155"), None, Outside),
        (None, Some("dstack155"), Outside),
        (Some(" DSTACK155 "), Some("dstack155"), Outside),
        (Some("dstack Dante"), Some("dstack Dante legs"), Outside),
        (Some(""), None, Outside),
        (None, None, Outside),
    ] {
        assert_eq!(rule_home(rule, display), want, "{rule:?} {display:?}");
    }
}

/// #409: a rule of one of dstack's side groups is told by either name too,
/// never by a name that only resembles it; the mDNS hub's group is not the
/// generic group whose name it starts with.
#[test]
fn a_rule_belongs_to_a_side_group_by_either_name() {
    use RuleHome::{DanteLeg, Outside, Side};
    let ndi = "dstack NDI off the Dante leg";
    let hub = "dstack Dante leg mDNS hub";
    assert_eq!(SIDE_GROUPS, [NDI_OFF_LEG, MDNS_HUB]);
    assert_eq!((NDI_OFF_LEG.name, MDNS_HUB.name), (ndi, hub));
    for (rule, display, want) in [
        (Some(ndi), Some(ndi), Side(0)),
        (Some(ndi), None, Side(0)),
        (None, Some(" DSTACK ndi OFF the dante leg "), Side(0)),
        (Some(hub), Some(hub), Side(1)),
        (None, Some(" DSTACK DANTE LEG MDNS HUB "), Side(1)),
        (Some("dstack Dante leg"), Some(hub), DanteLeg),
        (Some("dstack NDI off the Dante"), None, Outside),
        (Some("NDI off the Dante leg"), Some("Arena"), Outside),
        (Some("dstack Dante leg mDNS"), None, Outside),
    ] {
        assert_eq!(rule_home(rule, display), want, "{rule:?} {display:?}");
    }
}

/// #409, #357: dstack's final rule names of its side groups, each named
/// after its group, each once.
#[test]
fn the_side_groups_hold_dstacks_final_names() {
    assert_eq!(
        NDI_OFF_LEG.rules,
        [
            "dstack NDI off the Dante leg: Arena mDNS out",
            "dstack NDI off the Dante leg: Arena mDNS in",
        ]
    );
    assert_eq!(
        MDNS_HUB.rules,
        [
            "dstack Dante leg mDNS hub: UDP out to 5353",
            "dstack Dante leg mDNS hub: UDP out from 5353",
            "dstack Dante leg mDNS hub: UDP in to 5353",
            "dstack Dante leg mDNS hub: UDP in from 5353",
        ]
    );
    for side in SIDE_GROUPS {
        let mut unique = side.rules.to_vec();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), side.rules.len(), "{}", side.name);
        for rule in side.rules {
            assert!(rule.starts_with(&format!("{}: ", side.name)), "{rule}");
        }
    }
}

/// #322: a leftover rule of the old group reads as a Block rule outside the
/// group, in the group's own words.
#[test]
fn a_rule_of_the_old_group_is_named_outside_the_group() {
    let p = EnvProblem::FirewallBlockOutsideGroup(vec!["dstack155 obs64.exe in".to_string()]);
    assert_eq!(p.code(), "firewall_block_outside_group");
    assert_eq!(
        p.text_sk(),
        "brána firewall má zapnuté blokovacie pravidlá mimo skupiny dstack („dstack Dante \
         leg“): „dstack155 obs64.exe in“"
    );
}

/// #401: a group that only misses rules, or only holds rules it should
/// not, names just that.
#[test]
fn an_incomplete_group_names_only_what_differs() {
    let only_missing = EnvProblem::FirewallGroupIncomplete {
        missing: vec!["dstack Dante leg: UDP out".to_string()],
        unexpected: Vec::new(),
    };
    assert_eq!(
        only_missing.text_sk(),
        "skupina pravidiel „dstack Dante leg“ nemá pravidlá, aké vytvára skript dstack \
         dante-leg.ps1; chýbajúce pravidlá: „dstack Dante leg: UDP out“"
    );
    let only_unexpected = EnvProblem::FirewallGroupIncomplete {
        missing: Vec::new(),
        unexpected: vec!["dstack Dante leg: TCP in".to_string()],
    };
    assert_eq!(
        only_unexpected.text_sk(),
        "skupina pravidiel „dstack Dante leg“ nemá pravidlá, aké vytvára skript dstack \
         dante-leg.ps1; pravidlá navyše: „dstack Dante leg: TCP in“"
    );
    assert_eq!(only_unexpected.code(), "firewall_group_incomplete");
}

/// dstack's `dante-leg.ps1` names every rule `<group>: <what>`, each name
/// once, in either set; v0.6.295 only added rules (#401).
#[test]
fn every_generic_rule_is_named_after_its_group() {
    for (set, len) in [
        (&DANTE_LEG_RULE_NAMES[..], 12),
        (&DANTE_LEG_RULE_NAMES_BEFORE_0_6_295[..], 10),
    ] {
        for name in set {
            assert!(name.starts_with("dstack Dante leg: "), "{name}");
        }
        let mut unique = set.to_vec();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), len);
    }
    let added: Vec<&str> = DANTE_LEG_RULE_NAMES
        .into_iter()
        .filter(|n| !DANTE_LEG_RULE_NAMES_BEFORE_0_6_295.contains(n))
        .collect();
    assert_eq!(
        added,
        [
            "dstack Dante leg: UDP out",
            "dstack Dante leg: UDP out, from Dante's ports"
        ]
    );
}
