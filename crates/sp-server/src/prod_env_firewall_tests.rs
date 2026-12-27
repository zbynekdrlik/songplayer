//! #255 (dstack#155), #322 (dstack#264): the firewall's two accepted
//! states and every way a box misses them.

use sp_core::prod_env::firewall::{
    DANTE_LEG_RULE_NAMES, FirewallDefaults, FirewallMode, MDNS_HUB, NDI_OFF_LEG,
};
use sp_core::prod_env::{EnvProblem, FirewallProfile, Unreadable};

use super::*;
use crate::prod_env::{EnvFacts, verdict};

const ALLOW: FirewallDefaults = FirewallDefaults {
    inbound: 2,
    outbound: 2,
};

/// Windows' own default actions: inbound Block, outbound Allow.
const WINDOWS: FirewallDefaults = FirewallDefaults {
    inbound: 4,
    outbound: 2,
};

/// The first `group` rules of the group `dstack Dante leg` as dstack's
/// script makes them, and the named rules outside it.
fn rules(group: usize, outside: &[&str]) -> Option<BlockRules> {
    named(&DANTE_LEG_RULE_NAMES[..group], outside)
}

/// #401: the group's rules by name, and the named rules outside it.
fn named(group: &[&str], outside: &[&str]) -> Option<BlockRules> {
    let strings = |names: &[&str]| names.iter().map(|n| n.to_string()).collect();
    Some(BlockRules {
        dante_leg: strings(group),
        outside: strings(outside),
        ..BlockRules::default()
    })
}

/// Names as the problems carry them.
fn owned(names: &[&str]) -> Vec<String> {
    names.iter().map(|n| n.to_string()).collect()
}

/// The firewall facts alone (the rest of the box holds).
fn facts(
    firewall: [Option<bool>; 3],
    defaults: [Option<FirewallDefaults>; 3],
    block: Option<BlockRules>,
) -> EnvFacts {
    EnvFacts {
        firewall,
        firewall_defaults: defaults,
        firewall_rules: block,
        ..EnvFacts::default()
    }
}

/// #322 (dstack#264): dstack's generic Dante-leg filter as `dante-leg.ps1`
/// leaves resolume-snv and resolume-pp: every profile on with Allow both
/// ways, the group's 12 rules, nothing else.
fn standard() -> EnvFacts {
    facts([Some(true); 3], [Some(ALLOW); 3], rules(12, &[]))
}

use FirewallProfile::{Domain, Private, Public};

/// #340: the same firewall facts on a PC with a Dante leg (resolume-snv's
/// two networks: an enabled Dante output on 10.77.7.107).
fn with_leg(facts: EnvFacts) -> EnvFacts {
    EnvFacts {
        network: crate::prod_env::network::snv_example(),
        ..facts
    }
}

/// The firewall's problems in a whole verdict, by code.
fn firewall_codes(facts: &EnvFacts) -> Vec<String> {
    verdict(facts)
        .problems
        .iter()
        .map(EnvProblem::code)
        .filter(|code| code.contains("firewall"))
        .collect()
}

#[test]
fn every_profile_off_holds_whatever_its_rules_and_defaults() {
    for block in [rules(0, &[]), rules(3, &["Block X"]), None] {
        for defaults in [[Some(WINDOWS); 3], [Some(ALLOW); 3], [None; 3]] {
            let f = facts([Some(false); 3], defaults, block.clone());
            assert_eq!(problems(&f), [], "{block:?} {defaults:?}");
            assert_eq!(mode(&f, &problems(&f)), Some(FirewallMode::Off));
        }
    }
}

#[test]
fn dstacks_generic_filter_holds() {
    let f = standard();
    assert_eq!(problems(&f), []);
    assert_eq!(mode(&f, &problems(&f)), Some(FirewallMode::DanteLeg));
    // Through the whole verdict: no firewall problem.
    assert!(
        !verdict(&f)
            .problems
            .iter()
            .any(|p| p.code().starts_with("firewall")),
        "{:?}",
        verdict(&f).problems
    );
}

/// A firewall that is on and follows nothing of the standard (no group rule,
/// no default Allow): `firewall_on` for each profile on, nothing else, even
/// with the others off and Block rules elsewhere.
#[test]
fn a_profile_on_with_nothing_of_the_standard_is_a_firewall_that_is_on() {
    let all = facts([Some(true); 3], [Some(WINDOWS); 3], rules(0, &["Block X"]));
    assert_eq!(
        problems(&all),
        [
            EnvProblem::FirewallOn(Domain),
            EnvProblem::FirewallOn(Private),
            EnvProblem::FirewallOn(Public),
        ]
    );
    assert_eq!(mode(&all, &problems(&all)), Some(FirewallMode::Other));
    // An OFF profile's Allow defaults are no attempt at the standard.
    let one = facts(
        [Some(false), Some(true), Some(false)],
        [Some(ALLOW), Some(WINDOWS), Some(ALLOW)],
        rules(0, &[]),
    );
    assert_eq!(problems(&one), [EnvProblem::FirewallOn(Private)]);
    assert_eq!(mode(&one, &problems(&one)), Some(FirewallMode::Other));
}

#[test]
fn the_standard_with_a_profile_off_names_that_profile() {
    for (i, profile) in FirewallProfile::ALL.into_iter().enumerate() {
        let mut f = standard();
        f.firewall[i] = Some(false);
        assert_eq!(problems(&f), [EnvProblem::FirewallOff(profile)]);
        assert_eq!(mode(&f, &problems(&f)), Some(FirewallMode::Other));
    }
}

#[test]
fn the_standard_with_a_default_that_blocks_names_the_profile_and_the_actions() {
    let inbound = FirewallDefaults {
        inbound: 4,
        outbound: 2,
    };
    let outbound = FirewallDefaults {
        inbound: 2,
        outbound: 4,
    };
    let unset = FirewallDefaults {
        inbound: 0,
        outbound: 2,
    };
    for (i, profile) in FirewallProfile::ALL.into_iter().enumerate() {
        for defaults in [inbound, outbound, unset] {
            let mut f = standard();
            f.firewall_defaults[i] = Some(defaults);
            assert_eq!(
                problems(&f),
                [EnvProblem::FirewallDefaultBlock { profile, defaults }]
            );
            assert_eq!(mode(&f, &problems(&f)), Some(FirewallMode::Other));
        }
        let mut f = standard();
        f.firewall_defaults[i] = None;
        assert_eq!(
            problems(&f),
            [EnvProblem::Unreadable(Unreadable::FirewallDefaults(
                profile
            ))]
        );
    }
}

#[test]
fn a_block_rule_outside_the_group_is_named() {
    let f = facts(
        [Some(true); 3],
        [Some(ALLOW); 3],
        rules(12, &["Block X", "Block Y"]),
    );
    assert_eq!(
        problems(&f),
        [EnvProblem::FirewallBlockOutsideGroup(vec![
            "Block X".to_string(),
            "Block Y".to_string()
        ])]
    );
    assert_eq!(mode(&f, &problems(&f)), Some(FirewallMode::Other));
}

/// #401: the group is judged by its rules' names. A group short of rules of
/// dstack's set names them, a group with rules the set does not hold (a
/// foreign name, a second rule of one name) names those.
#[test]
fn the_group_holds_exactly_dstacks_rules_by_name() {
    let old = DANTE_LEG_RULE_NAMES;
    let incomplete = |missing: &[&str], unexpected: &[&str]| {
        vec![EnvProblem::FirewallGroupIncomplete {
            missing: owned(missing),
            unexpected: owned(unexpected),
        }]
    };
    let cases = [
        (rules(1, &[]), incomplete(&old[1..], &[])),
        (rules(11, &[]), incomplete(&old[11..], &[])),
        (
            named(&[&old[..], &["dstack Dante leg: Block Z"]].concat(), &[]),
            incomplete(&[], &["dstack Dante leg: Block Z"]),
        ),
        (
            named(&[&old[..], &old[..4]].concat(), &[]),
            incomplete(&[], &old[..4]),
        ),
        (
            named(&[&["dstack Dante leg: TCP"], &old[1..]].concat(), &[]),
            incomplete(&old[..1], &["dstack Dante leg: TCP"]),
        ),
    ];
    for (block, want) in cases {
        let f = facts([Some(true); 3], [Some(ALLOW); 3], block);
        assert_eq!(problems(&f), want, "{:?}", f.firewall_rules);
        assert_eq!(mode(&f, &problems(&f)), Some(FirewallMode::Other));
    }
    // No rule of the group, the defaults allowing: the standard, incomplete.
    let f = facts([Some(true); 3], [Some(ALLOW); 3], rules(0, &[]));
    assert_eq!(problems(&f), incomplete(&old, &[]));
    // A group rule alone is an attempt: Windows' defaults then fail.
    let f = facts(
        [Some(true), Some(true), Some(false)],
        [Some(WINDOWS); 3],
        rules(3, &["Block X"]),
    );
    assert_eq!(
        problems(&f),
        [
            EnvProblem::FirewallDefaultBlock {
                profile: Domain,
                defaults: WINDOWS
            },
            EnvProblem::FirewallDefaultBlock {
                profile: Private,
                defaults: WINDOWS
            },
            EnvProblem::FirewallOff(Public),
            EnvProblem::FirewallBlockOutsideGroup(vec!["Block X".to_string()]),
            EnvProblem::FirewallGroupIncomplete {
                missing: owned(&old[3..]),
                unexpected: Vec::new(),
            },
        ]
    );
}

/// #401 (dstack#616): dstack v0.6.295+'s `dante-leg.ps1` makes 12 rules
/// (`UDP out`, `UDP out, from Dante's ports` added): that group holds, in
/// any order, alone and with a Dante leg.
#[test]
fn dstack_v0_6_295s_twelve_rules_hold() {
    let twelve = facts(
        [Some(true); 3],
        [Some(ALLOW); 3],
        named(&DANTE_LEG_RULE_NAMES, &[]),
    );
    assert_eq!(problems(&twelve), []);
    assert_eq!(
        mode(&twelve, &problems(&twelve)),
        Some(FirewallMode::DanteLeg)
    );
    let mut reversed = DANTE_LEG_RULE_NAMES;
    reversed.reverse();
    let f = facts([Some(true); 3], [Some(ALLOW); 3], named(&reversed, &[]));
    assert_eq!(problems(&f), []);
    let f = with_leg(twelve);
    assert_eq!(firewall_codes(&f), Vec::<String>::new());
    assert_eq!(
        crate::prod_env::status_of(&crate::prod_env::Check::Read(f), 1)
            .0
            .firewall
            .dante_leg_group_rules,
        Some(12)
    );
}

/// #409: the 10 rules `dante-leg.ps1` made before v0.6.295 left the leg's
/// UDP out open. Both PCs hold the 12 since 27.12.2026: the 10 are a
/// problem that names the two missing rules.
#[test]
fn the_ten_rules_before_v0_6_295_no_longer_hold() {
    let added = [
        "dstack Dante leg: UDP out",
        "dstack Dante leg: UDP out, from Dante's ports",
    ];
    let ten: Vec<&str> = DANTE_LEG_RULE_NAMES
        .into_iter()
        .filter(|n| !added.contains(n))
        .collect();
    assert_eq!(ten.len(), 10);
    let f = facts([Some(true); 3], [Some(ALLOW); 3], named(&ten, &[]));
    assert_eq!(
        problems(&f),
        [EnvProblem::FirewallGroupIncomplete {
            missing: owned(&added),
            unexpected: Vec::new(),
        }]
    );
    assert_eq!(mode(&f, &problems(&f)), Some(FirewallMode::Other));
}

/// #401: 11 rules, the 12 short of `UDP out`: the problem names it.
#[test]
fn an_eleven_rule_group_names_its_missing_udp_out() {
    let eleven: Vec<&str> = DANTE_LEG_RULE_NAMES
        .into_iter()
        .filter(|n| *n != "dstack Dante leg: UDP out")
        .collect();
    let f = facts([Some(true); 3], [Some(ALLOW); 3], named(&eleven, &[]));
    assert_eq!(
        problems(&f),
        [EnvProblem::FirewallGroupIncomplete {
            missing: owned(&["dstack Dante leg: UDP out"]),
            unexpected: Vec::new(),
        }]
    );
    assert_eq!(mode(&f, &problems(&f)), Some(FirewallMode::Other));
}

/// #401: a rule in the group whose name no set of dstack's holds is named.
#[test]
fn an_unknown_rule_in_the_group_is_named() {
    let f = facts(
        [Some(true); 3],
        [Some(ALLOW); 3],
        named(
            &[
                &DANTE_LEG_RULE_NAMES[..],
                &["dstack Dante leg: UDP out, test"],
            ]
            .concat(),
            &[],
        ),
    );
    assert_eq!(
        problems(&f),
        [EnvProblem::FirewallGroupIncomplete {
            missing: Vec::new(),
            unexpected: owned(&["dstack Dante leg: UDP out, test"]),
        }]
    );
    assert_eq!(mode(&f, &problems(&f)), Some(FirewallMode::Other));
}

/// #401: a rule's name matches with its padding and ASCII case ignored, as
/// the group's own name does.
#[test]
fn a_rule_name_matches_with_padding_and_case_ignored() {
    let old = DANTE_LEG_RULE_NAMES;
    let mut names: Vec<String> = owned(&old);
    names[0] = format!(" {} ", old[0].to_ascii_uppercase());
    names[11] = old[11].to_ascii_lowercase();
    let f = facts(
        [Some(true); 3],
        [Some(ALLOW); 3],
        Some(BlockRules {
            dante_leg: names,
            ..BlockRules::default()
        }),
    );
    assert_eq!(problems(&f), []);
    // Another name is no match, whatever its case.
    let mut f = f;
    if let Some(rules) = f.firewall_rules.as_mut() {
        rules.dante_leg[1] = "dstack Dante leg: TCP outx".to_string();
    }
    assert_eq!(
        problems(&f),
        [EnvProblem::FirewallGroupIncomplete {
            missing: owned(&old[1..2]),
            unexpected: owned(&["dstack Dante leg: TCP outx"]),
        }]
    );
}

/// The whole group alone is an attempt too: Windows' defaults then fail,
/// and nothing of the rules does.
#[test]
fn the_whole_group_alone_is_an_attempt() {
    let f = facts(
        [Some(true), Some(true), Some(false)],
        [Some(WINDOWS); 3],
        rules(12, &[]),
    );
    assert_eq!(
        problems(&f),
        [
            EnvProblem::FirewallDefaultBlock {
                profile: Domain,
                defaults: WINDOWS
            },
            EnvProblem::FirewallDefaultBlock {
                profile: Private,
                defaults: WINDOWS
            },
            EnvProblem::FirewallOff(Public),
        ]
    );
}

/// #322: dstack#155's per-box group `dstack155` is no longer accepted. Its
/// rules are no rules of the group, so the reader names them outside it
/// (`prod_env_read_tests_firewall.rs`), and they are judged like any other
/// foreign Block rule.
#[test]
fn rules_of_the_old_group_are_block_rules_outside_the_group() {
    // A PC that never switched: the old group's 14 rules, Allow defaults.
    let old: Vec<String> = (1..=14).map(|i| format!("dstack155 rule {i}")).collect();
    let never_switched = facts(
        [Some(true); 3],
        [Some(ALLOW); 3],
        Some(BlockRules {
            outside: old.clone(),
            ..BlockRules::default()
        }),
    );
    assert_eq!(
        problems(&never_switched),
        [
            EnvProblem::FirewallBlockOutsideGroup(old),
            EnvProblem::FirewallGroupIncomplete {
                missing: owned(&DANTE_LEG_RULE_NAMES),
                unexpected: Vec::new(),
            },
        ]
    );
    assert_eq!(
        mode(&never_switched, &problems(&never_switched)),
        Some(FirewallMode::Other)
    );
    // A switch that left one old rule behind: the generic group is whole,
    // the leftover is named.
    let leftover = facts(
        [Some(true); 3],
        [Some(ALLOW); 3],
        rules(12, &["dstack155 obs64.exe in"]),
    );
    assert_eq!(
        problems(&leftover),
        [EnvProblem::FirewallBlockOutsideGroup(vec![
            "dstack155 obs64.exe in".to_string()
        ])]
    );
    assert_eq!(
        mode(&leftover, &problems(&leftover)),
        Some(FirewallMode::Other)
    );
    // Old-group rules are no attempt at the standard: with Windows' own
    // defaults and no rule of the group the firewall is simply on.
    let plain = facts(
        [Some(true); 3],
        [Some(WINDOWS); 3],
        rules(0, &["dstack155 obs64.exe in", "dstack155 TCP out"]),
    );
    assert_eq!(
        problems(&plain),
        [
            EnvProblem::FirewallOn(Domain),
            EnvProblem::FirewallOn(Private),
            EnvProblem::FirewallOn(Public),
        ]
    );
    assert_eq!(mode(&plain, &problems(&plain)), Some(FirewallMode::Other));
}

/// The rules not read with a profile on: never taken as the standard, the
/// box is judged in full.
#[test]
fn unread_rules_with_a_profile_on_are_unreadable() {
    let f = facts([Some(true); 3], [Some(ALLOW); 3], None);
    assert_eq!(
        problems(&f),
        [EnvProblem::Unreadable(Unreadable::FirewallRules)]
    );
    assert_eq!(mode(&f, &problems(&f)), Some(FirewallMode::Other));
    let f = facts(
        [Some(true), Some(false), Some(false)],
        [Some(WINDOWS), None, None],
        None,
    );
    assert_eq!(
        problems(&f),
        [
            EnvProblem::FirewallDefaultBlock {
                profile: Domain,
                defaults: WINDOWS
            },
            EnvProblem::FirewallOff(Private),
            EnvProblem::FirewallOff(Public),
            EnvProblem::Unreadable(Unreadable::FirewallRules),
        ]
    );
}

#[test]
fn an_unread_profile_is_named_and_nothing_else_is_judged() {
    let mut f = standard();
    f.firewall = [None, Some(true), None];
    f.firewall_rules = rules(0, &["Block X"]);
    assert_eq!(
        problems(&f),
        [
            EnvProblem::Unreadable(Unreadable::Firewall(Domain)),
            EnvProblem::Unreadable(Unreadable::Firewall(Public)),
        ]
    );
    assert_eq!(mode(&f, &problems(&f)), None);
}

/// #340: with a Dante leg, every profile off is ONE problem of its own,
/// whatever the rules and the default actions read (off, they filter
/// nothing); the mode still names the state the profiles are in.
#[test]
fn every_profile_off_with_a_dante_leg_is_one_problem() {
    for block in [rules(0, &[]), rules(12, &[]), rules(3, &["Block X"]), None] {
        for defaults in [[Some(WINDOWS); 3], [Some(ALLOW); 3], [None; 3]] {
            let f = with_leg(facts([Some(false); 3], defaults, block.clone()));
            assert_eq!(
                problems(&f),
                [EnvProblem::FirewallOffWithDanteLeg],
                "{block:?} {defaults:?}"
            );
            assert_eq!(mode(&f, &problems(&f)), Some(FirewallMode::Off));
        }
    }
    // Through the whole verdict: exactly that one, and the box fails.
    let f = with_leg(facts([Some(false); 3], [Some(ALLOW); 3], rules(12, &[])));
    assert_eq!(firewall_codes(&f), ["firewall_off_with_dante_leg"]);
    assert!(!verdict(&f).ok);
}

/// #340: a PC with no Dante leg keeps "off = clean" (the owner,
/// 11.11.2026: Dante is one audio path, a PC without it passes clean).
/// The outputs unread is no leg either: that is its own problem.
#[test]
fn every_profile_off_with_no_dante_leg_holds() {
    use crate::prod_env::network::{NetworkFacts, has_leg, snv_example};
    let off = facts([Some(false); 3], [Some(WINDOWS); 3], rules(0, &[]));
    assert!(!has_leg(&off.network));
    assert_eq!(firewall_codes(&off), Vec::<String>::new());
    // SNV's adapters and routes with no enabled Dante output.
    let no_output = EnvFacts {
        network: NetworkFacts {
            dante_ips: Some(Vec::new()),
            ..snv_example()
        },
        ..off.clone()
    };
    assert!(!has_leg(&no_output.network));
    assert_eq!(problems(&no_output), []);
    let unread = EnvFacts {
        network: NetworkFacts {
            dante_ips: None,
            ..snv_example()
        },
        ..off
    };
    assert!(!has_leg(&unread.network));
    assert_eq!(problems(&unread), []);
    assert!(has_leg(&snv_example()));
}

/// #340: both production PCs today (a Dante leg, dstack's standard) read
/// clean.
#[test]
fn dstacks_standard_with_a_dante_leg_holds() {
    let f = with_leg(standard());
    assert_eq!(problems(&f), []);
    assert_eq!(mode(&f, &problems(&f)), Some(FirewallMode::DanteLeg));
    assert_eq!(firewall_codes(&f), Vec::<String>::new());
}

/// #340: a firewall that is partly on, or unread, reads on a PC with a
/// Dante leg exactly as on one without: the new problem is for every
/// profile off only.
#[test]
fn a_dante_leg_changes_no_other_firewall_verdict() {
    let mut one_off = standard();
    one_off.firewall[2] = Some(false);
    let cases = [
        // Simply on: nothing of the standard.
        facts([Some(true); 3], [Some(WINDOWS); 3], rules(0, &["Block X"])),
        facts(
            [Some(false), Some(true), Some(false)],
            [Some(WINDOWS); 3],
            rules(0, &[]),
        ),
        // The standard with a profile off, a default that blocks, a rule
        // outside the group, a group that is short.
        one_off,
        facts([Some(true); 3], [Some(WINDOWS); 3], rules(12, &[])),
        facts([Some(true); 3], [Some(ALLOW); 3], rules(12, &["Block X"])),
        facts([Some(true); 3], [Some(ALLOW); 3], rules(11, &[])),
        facts([Some(true); 3], [Some(ALLOW); 3], None),
        // A profile unread, the others off.
        facts([None, Some(false), Some(false)], [None; 3], rules(0, &[])),
    ];
    for f in cases {
        let plain = problems(&f);
        assert!(!plain.is_empty(), "{f:?}");
        let leg = with_leg(f.clone());
        assert_eq!(problems(&leg), plain, "{:?}", f.firewall);
        assert!(
            !plain.contains(&EnvProblem::FirewallOffWithDanteLeg),
            "{:?}",
            f.firewall
        );
        assert_eq!(mode(&leg, &problems(&leg)), mode(&f, &plain));
    }
}

/// #340: `scripts/setup-prod-pc.ps1` blocks on the same state under the
/// same code, by its own Dante-leg fact (each line matched alone: a
/// Windows checkout holds the script with CRLF line ends).
#[test]
fn the_setup_script_blocks_a_dante_leg_with_the_firewall_off() {
    let script = include_str!("../../../scripts/setup-prod-pc.ps1");
    let code = EnvProblem::FirewallOffWithDanteLeg.code();
    assert_eq!(code, "firewall_off_with_dante_leg");
    let blocker = format!("New-ProdPcBlocker '{code}' ");
    let lines: Vec<&str> = script.lines().collect();
    let at: Vec<usize> = (0..lines.len())
        .filter(|&i| lines[i].contains(&blocker))
        .collect();
    assert_eq!(at.len(), 1, "{blocker}");
    // Inside the every-profile-off branch, under the leg's own test.
    let [i] = at[..] else { unreachable!() };
    assert!(i >= 2, "{blocker}");
    assert_eq!(lines[i - 1].trim(), "if (Test-ProdPcDanteLeg $Facts) {");
    assert_eq!(lines[i - 2].trim(), "if ($on.Count -eq 0) {");
}

#[test]
fn a_rule_is_named_in_the_group_or_outside_it() {
    let mut r = BlockRules::default();
    r.add(RuleHome::DanteLeg, "a".to_string());
    r.add(RuleHome::DanteLeg, "b".to_string());
    r.add(RuleHome::Outside, "Block X".to_string());
    r.add(RuleHome::Side(1), "d".to_string());
    r.add(RuleHome::Side(0), "c".to_string());
    assert_eq!(
        r,
        BlockRules {
            dante_leg: vec!["a".to_string(), "b".to_string()],
            side: [vec!["c".to_string()], vec!["d".to_string()]],
            outside: vec!["Block X".to_string()],
        }
    );
}

/// #409: resolume-snv as dstack left it on 17.12.2026: the 12-rule group and
/// `ndi` rules of the group `dstack NDI off the Dante leg`.
fn with_ndi_rules(ndi: &[&str]) -> EnvFacts {
    with_side_rules(ndi, &[])
}

/// #409, #357: the 12-rule group, `ndi` rules of the NDI group and `hub`
/// rules of the mDNS hub's.
fn with_side_rules(ndi: &[&str], hub: &[&str]) -> EnvFacts {
    facts(
        [Some(true); 3],
        [Some(ALLOW); 3],
        Some(BlockRules {
            dante_leg: owned(&DANTE_LEG_RULE_NAMES),
            side: [owned(ndi), owned(hub)],
            outside: Vec::new(),
        }),
    )
}

/// The problem a side group's content gives.
fn side_problem(group: &str, missing: &[&str], unexpected: &[&str]) -> EnvProblem {
    EnvProblem::FirewallSideGroupIncomplete {
        group: group.to_string(),
        missing: owned(missing),
        unexpected: owned(unexpected),
    }
}

/// #409 (dstack#609): dstack's two rules that keep Arena's NDI off the Dante
/// leg hold, in any order, padding and case ignored; so does a PC without
/// them.
#[test]
fn dstacks_ndi_rules_hold_beside_the_group() {
    let [out, into] = [NDI_OFF_LEG.rules[0], NDI_OFF_LEG.rules[1]];
    let shouted = out.to_uppercase();
    let padded = format!(" {shouted} ");
    for ndi in [&[][..], &[out, into], &[into, out], &[into, &padded]] {
        let f = with_ndi_rules(ndi);
        assert_eq!(problems(&f), [], "{ndi:?}");
        assert_eq!(mode(&f, &[]), Some(FirewallMode::DanteLeg), "{ndi:?}");
    }
}

/// #409: any other content of that group is named: one rule of the two, a
/// rule dstack did not name, a doubled one.
#[test]
fn an_ndi_group_that_is_not_dstacks_two_rules_is_named() {
    let [out, into] = [NDI_OFF_LEG.rules[0], NDI_OFF_LEG.rules[1]];
    let obs = "dstack NDI off the Dante leg: OBS mDNS out";
    for (ndi, missing, unexpected) in [
        (&[out][..], &[into][..], &[][..]),
        (&[into], &[out], &[]),
        (&[out, into, obs], &[], &[obs]),
        (&[out, out], &[into], &[out]),
        (&[obs], &[out, into], &[obs]),
    ] {
        let f = with_ndi_rules(ndi);
        let found = problems(&f);
        assert_eq!(
            found,
            [side_problem(NDI_OFF_LEG.name, missing, unexpected)],
            "{ndi:?}"
        );
        assert_eq!(mode(&f, &found), Some(FirewallMode::Other), "{ndi:?}");
    }
}

/// #409: the NDI group alone is no attempt at the standard: with Windows'
/// own defaults and no rule of the group the firewall is simply on.
#[test]
fn the_ndi_group_alone_is_no_attempt() {
    let f = facts(
        [Some(true); 3],
        [Some(WINDOWS); 3],
        Some(BlockRules {
            side: [owned(NDI_OFF_LEG.rules), owned(MDNS_HUB.rules)],
            ..BlockRules::default()
        }),
    );
    assert_eq!(
        problems(&f),
        [
            EnvProblem::FirewallOn(Domain),
            EnvProblem::FirewallOn(Private),
            EnvProblem::FirewallOn(Public),
        ]
    );
}

/// #357 (dstack#612): the mDNS hub's four rules hold beside the generic
/// group, with or without the NDI group, in any order; so does none.
#[test]
fn dstacks_mdns_hub_rules_hold_beside_the_group() {
    let mut reversed = MDNS_HUB.rules.to_vec();
    reversed.reverse();
    let shouted: Vec<String> = MDNS_HUB.rules.iter().map(|r| r.to_uppercase()).collect();
    let shouted: Vec<&str> = shouted.iter().map(String::as_str).collect();
    for (ndi, hub) in [
        (&[][..], MDNS_HUB.rules),
        (NDI_OFF_LEG.rules, MDNS_HUB.rules),
        (&[], &reversed[..]),
        (&[], &shouted[..]),
        (NDI_OFF_LEG.rules, &[]),
    ] {
        let f = with_side_rules(ndi, hub);
        assert_eq!(problems(&f), [], "{hub:?}");
        assert_eq!(mode(&f, &[]), Some(FirewallMode::DanteLeg), "{hub:?}");
    }
}

/// #357: any other content of the hub's group is named with its group: three
/// of the four, a rule dstack did not name; each side group on its own.
#[test]
fn an_mdns_hub_group_that_is_not_all_four_rules_is_named() {
    let [a, b, c, d] = [
        MDNS_HUB.rules[0],
        MDNS_HUB.rules[1],
        MDNS_HUB.rules[2],
        MDNS_HUB.rules[3],
    ];
    let extra = "dstack Dante leg mDNS hub: TCP in";
    for (hub, missing, unexpected) in [
        (&[a, b, c][..], &[d][..], &[][..]),
        (&[a, b, c, d, extra], &[], &[extra]),
        (&[d], &[a, b, c], &[]),
    ] {
        let f = with_side_rules(&[], hub);
        let found = problems(&f);
        assert_eq!(
            found,
            [side_problem(MDNS_HUB.name, missing, unexpected)],
            "{hub:?}"
        );
        assert_eq!(mode(&f, &found), Some(FirewallMode::Other), "{hub:?}");
    }
    // Both side groups wrong: each named, in `SIDE_GROUPS`' order.
    let ndi_out = NDI_OFF_LEG.rules[0];
    let f = with_side_rules(&[ndi_out], &[a]);
    assert_eq!(
        problems(&f),
        [
            side_problem(NDI_OFF_LEG.name, &[NDI_OFF_LEG.rules[1]], &[]),
            side_problem(MDNS_HUB.name, &[b, c, d], &[]),
        ]
    );
}

/// #322, #401: `scripts/setup-prod-pc.ps1` judges the same rules by name
/// and the same group.
#[test]
fn the_setup_script_knows_dstacks_generic_rules() {
    use sp_core::prod_env::firewall::DANTE_LEG_GROUP;
    // A Windows checkout holds the script with CRLF line ends.
    let script = include_str!("../../../scripts/setup-prod-pc.ps1").replace("\r\n", "\n");
    for (function, set) in [
        ("Get-ProdPcDanteLegRuleNames", &DANTE_LEG_RULE_NAMES[..]),
        ("Get-ProdPcNdiRuleNames", NDI_OFF_LEG.rules),
        ("Get-ProdPcHubRuleNames", MDNS_HUB.rules),
    ] {
        // dstack's names hold an apostrophe: doubled in a single-quoted
        // PowerShell string.
        let quoted: Vec<String> = set
            .iter()
            .map(|n| format!("'{}'", n.replace('\'', "''")))
            .collect();
        let names = format!(
            "function {function} {{\n    return @({})\n}}",
            quoted.join(", ")
        );
        assert!(script.contains(&names), "{names}");
    }
    for (function, name) in [
        ("Get-ProdPcFirewallGroup", DANTE_LEG_GROUP),
        ("Get-ProdPcNdiGroup", NDI_OFF_LEG.name),
        ("Get-ProdPcHubGroup", MDNS_HUB.name),
    ] {
        let group = format!("function {function} {{\n    return '{name}'\n}}");
        assert!(script.contains(&group), "{group}");
    }
    assert!(script.contains("New-ProdPcBlocker 'firewall_side_group_incomplete' "));
    assert!(
        !script.contains("Before0_6_295"),
        "the older set is gone (#409)"
    );
}
