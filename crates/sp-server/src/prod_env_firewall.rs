//! #255 (dstack#155, the owner's ruling of 10.11.2026), #322 (dstack#264):
//! the firewall's verdict. Two states are accepted
//! (`sp_core::prod_env::firewall`):
//!
//! - every profile off, on a PC with no Dante leg only (#340: with a leg,
//!   `network::has_leg`, it is the ONE problem `firewall_off_with_dante_leg`:
//!   the group's Block rules filter nothing while the profiles are off);
//! - dstack's generic Dante-leg filter (#322): every profile on, its default
//!   actions Allow, every enabled Block rule in the group `dstack Dante
//!   leg`, whose rules are, by name, exactly one set dstack's
//!   `dante-leg.ps1` makes (#401: `DANTE_LEG_RULE_SETS`, the 12 of v0.6.295+
//!   and, until dstack re-applies it everywhere, the older 10). The per-box
//!   group `dstack155` is no longer accepted: a rule of it is a Block rule
//!   outside the group. Beside it dstack's side groups (#409, `SIDE_GROUPS`:
//!   Arena's mDNS off the Dante leg, dstack#609; the leg's 5353 left to the
//!   mDNS hub, dstack#612) may each hold exactly its rules, or none; none is
//!   an attempt at the standard by itself.
//!
//! Which one the box means: the standard is "attempted" once the group
//! holds a rule, a profile that is on allows by default, or the rules could
//! not be listed (then the box is judged in full, so nothing unread passes).
//! A box with a profile on and none of that is simply a firewall that is on:
//! `firewall_on:<profile>` for each, nothing else. An attempted standard is
//! judged fact by fact, every profile in order (`firewall_off` for one that
//! is off, the default actions of one that is on), then the rules.

use sp_core::prod_env::firewall::{DANTE_LEG_RULE_SETS, FirewallMode, RuleHome, SIDE_GROUPS};
use sp_core::prod_env::{EnvProblem, FirewallProfile, Unreadable};

use super::EnvFacts;

/// The enabled Block rules of the active store.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BlockRules {
    /// #322, #401: the names of those in the group `dstack Dante leg`.
    pub dante_leg: Vec<String>,
    /// #409: the names of those in each of dstack's side groups, in the
    /// order of `SIDE_GROUPS`.
    pub side: [Vec<String>; SIDE_GROUPS.len()],
    /// The names of those outside every group.
    pub outside: Vec<String>,
}

impl BlockRules {
    /// Records one rule by `name` where it belongs (`home`).
    pub fn add(&mut self, home: RuleHome, name: String) {
        match home {
            RuleHome::DanteLeg => self.dante_leg.push(name),
            RuleHome::Side(i) => self.side[i].push(name),
            RuleHome::Outside => self.outside.push(name),
        }
    }
}

/// #401: how the group's rule names differ from the closest set of
/// `DANTE_LEG_RULE_SETS` (the names missing from it, the rules it does not
/// hold), or `None` when they are exactly one set. A name matches with its
/// padding and ASCII case ignored, as the group's own name does; a second
/// rule of one name is one the set does not hold. The closest set is the one
/// with the fewest differences, the first of equally close ones.
pub fn group_difference(names: &[String]) -> Option<(Vec<String>, Vec<String>)> {
    let mut closest: Option<(Vec<String>, Vec<String>)> = None;
    for set in DANTE_LEG_RULE_SETS {
        let (missing, unexpected) = set_difference(set, names);
        if missing.is_empty() && unexpected.is_empty() {
            return None;
        }
        let differences = missing.len() + unexpected.len();
        if closest
            .as_ref()
            .is_none_or(|(m, u)| differences < m.len() + u.len())
        {
            closest = Some((missing, unexpected));
        }
    }
    closest
}

/// #409: how a side group's rule names differ from its `rules`, or `None`
/// when the group holds none or exactly those.
fn side_group_difference(rules: &[&str], names: &[String]) -> Option<(Vec<String>, Vec<String>)> {
    if names.is_empty() {
        return None;
    }
    let (missing, unexpected) = set_difference(rules, names);
    (!missing.is_empty() || !unexpected.is_empty()).then_some((missing, unexpected))
}

/// The names of `set` no rule has, and the rules no name of `set` is left
/// for (each name of the set matches one rule).
fn set_difference(set: &[&str], names: &[String]) -> (Vec<String>, Vec<String>) {
    let mut matched = vec![false; set.len()];
    let mut unexpected = Vec::new();
    for name in names {
        let slot = (0..set.len()).find(|&i| !matched[i] && same_name(set[i], name));
        match slot {
            Some(i) => matched[i] = true,
            None => unexpected.push(name.clone()),
        }
    }
    let missing = (0..set.len())
        .filter(|&i| !matched[i])
        .map(|i| set[i].to_string())
        .collect();
    (missing, unexpected)
}

/// A rule's name is `wanted`, padding and ASCII case ignored.
fn same_name(wanted: &str, name: &str) -> bool {
    name.trim().eq_ignore_ascii_case(wanted)
}

/// Every firewall problem, in order: each profile that cannot be read
/// (nothing else is judged then), else, with every profile off, #340's one
/// problem on a PC with a Dante leg, else, with a profile on, the state the
/// box is in (module doc).
pub fn problems(facts: &EnvFacts) -> Vec<EnvProblem> {
    let mut problems = Vec::new();
    for (profile, on) in FirewallProfile::ALL.into_iter().zip(facts.firewall) {
        if on.is_none() {
            problems.push(EnvProblem::Unreadable(Unreadable::Firewall(profile)));
        }
    }
    if !problems.is_empty() {
        return problems;
    }
    if !facts.firewall.contains(&Some(true)) {
        if super::network::has_leg(&facts.network) {
            problems.push(EnvProblem::FirewallOffWithDanteLeg);
        }
        return problems;
    }
    let profiles = FirewallProfile::ALL.into_iter().enumerate();
    let defaults_allow = profiles.clone().any(|(i, _)| {
        facts.firewall[i] == Some(true) && facts.firewall_defaults[i].is_some_and(|d| d.allow())
    });
    let attempted = match &facts.firewall_rules {
        Some(rules) => !rules.dante_leg.is_empty() || defaults_allow,
        None => true,
    };
    for (i, profile) in profiles {
        match (facts.firewall[i], attempted) {
            (Some(true), false) => problems.push(EnvProblem::FirewallOn(profile)),
            (Some(true), true) => match facts.firewall_defaults[i] {
                None => problems.push(EnvProblem::Unreadable(Unreadable::FirewallDefaults(
                    profile,
                ))),
                Some(d) if !d.allow() => problems.push(EnvProblem::FirewallDefaultBlock {
                    profile,
                    defaults: d,
                }),
                Some(_) => {}
            },
            (_, true) => problems.push(EnvProblem::FirewallOff(profile)),
            (_, false) => {}
        }
    }
    if !attempted {
        return problems;
    }
    match &facts.firewall_rules {
        None => problems.push(EnvProblem::Unreadable(Unreadable::FirewallRules)),
        Some(rules) => {
            if !rules.outside.is_empty() {
                problems.push(EnvProblem::FirewallBlockOutsideGroup(rules.outside.clone()));
            }
            if let Some((missing, unexpected)) = group_difference(&rules.dante_leg) {
                problems.push(EnvProblem::FirewallGroupIncomplete {
                    missing,
                    unexpected,
                });
            }
            for (group, names) in SIDE_GROUPS.iter().zip(&rules.side) {
                if let Some((missing, unexpected)) = side_group_difference(group.rules, names) {
                    problems.push(EnvProblem::FirewallSideGroupIncomplete {
                        group: group.name.to_string(),
                        missing,
                        unexpected,
                    });
                }
            }
        }
    }
    problems
}

/// The accepted state the firewall is in, given its problems: `None` while
/// a profile is unread, `Off` with every profile off (a state, not a
/// verdict: #340's problem says when a PC with a Dante leg may not be in
/// it), `DanteLeg` with every profile on and no firewall problem, else
/// `Other`.
pub fn mode(facts: &EnvFacts, problems: &[EnvProblem]) -> Option<FirewallMode> {
    if facts.firewall.contains(&None) {
        return None;
    }
    if facts.firewall == [Some(false); 3] {
        return Some(FirewallMode::Off);
    }
    if facts.firewall == [Some(true); 3] && problems.is_empty() {
        return Some(FirewallMode::DanteLeg);
    }
    Some(FirewallMode::Other)
}

#[cfg(test)]
#[path = "prod_env_firewall_tests.rs"]
mod tests;
