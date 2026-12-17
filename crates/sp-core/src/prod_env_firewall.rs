//! #255 (dstack#155, the owner's ruling of 10.11.2026): the firewall rule
//! follows dstack's two-network standard (dstack `docs/two-networks.md` §3).
//! A production PC is in one of two states:
//!
//! - **off**: every profile off, accepted only on a PC with no Dante leg
//!   (#340: with a leg it is `firewall_off_with_dante_leg`, the leg is
//!   unfiltered);
//! - **dante_leg** (#322, dstack#264: the generic Dante-leg filter, the
//!   same on every PC): every profile on, each default action (inbound and
//!   outbound) Allow, every enabled Block rule in the group
//!   [`DANTE_LEG_GROUP`], whose rules are, by name, exactly one set of
//!   [`DANTE_LEG_RULE_SETS`] (#401), or in dstack's second group
//!   [`NDI_OFF_LEG_GROUP`] (#409, dstack#609), which holds none or exactly
//!   its [`NDI_OFF_LEG_RULE_NAMES`].
//!
//! Anything else is a problem. dstack#155's per-box group `dstack155` is no
//! longer accepted (#322: every PC moved to the generic filter): its rules
//! read as Block rules outside the group. This module names the facts and
//! their Slovak words; sp-server's `prod_env::firewall` decides.

use serde::{Deserialize, Serialize};

/// #322 (dstack#264): the generic Dante-leg group dstack's
/// `tools/windows/dante-leg.ps1` creates, identical on every PC.
pub const DANTE_LEG_GROUP: &str = "dstack Dante leg";

/// The rules of [`DANTE_LEG_GROUP`] by `DisplayName`, as dstack v0.6.295+'s
/// `dante-leg.ps1` (`Get-DanteLegRules`, read at v0.6.305) creates them, in
/// its order, every one an enabled Block rule bound to the Dante adapter
/// alone (#401: v0.6.295 added `UDP out` and `UDP out, from Dante's ports`,
/// dstack#609's allow list). The in-process check and
/// `scripts/setup-prod-pc.ps1` judge the group by these names (a test pins
/// the script's lists to these), dstack's own `dante-leg.ps1 -Mode check`
/// by their shapes.
pub const DANTE_LEG_RULE_NAMES: [&str; 12] = [
    "dstack Dante leg: TCP in",
    "dstack Dante leg: TCP out",
    "dstack Dante leg: UDP in",
    "dstack Dante leg: UDP in, ephemeral ports",
    "dstack Dante leg: UDP out",
    "dstack Dante leg: UDP out, from Dante's ports",
    "dstack Dante leg: svchost.exe UDP inbound",
    "dstack Dante leg: svchost.exe UDP outbound",
    "dstack Dante leg: mDNSResponder.exe UDP inbound",
    "dstack Dante leg: mDNSResponder.exe UDP outbound",
    "dstack Dante leg: mDNSResponder.exe (x86) UDP inbound",
    "dstack Dante leg: mDNSResponder.exe (x86) UDP outbound",
];

/// The group's rules as `dante-leg.ps1` made them before dstack v0.6.295
/// (v0.6.123 to v0.6.294: no UDP out rule). Accepted only until dstack
/// re-applies its v0.6.295+ script on every PC (resolume-snv still held
/// this set on 16.12.2026); then this set is deleted.
pub const DANTE_LEG_RULE_NAMES_BEFORE_0_6_295: [&str; 10] = [
    "dstack Dante leg: TCP in",
    "dstack Dante leg: TCP out",
    "dstack Dante leg: UDP in",
    "dstack Dante leg: UDP in, ephemeral ports",
    "dstack Dante leg: svchost.exe UDP inbound",
    "dstack Dante leg: svchost.exe UDP outbound",
    "dstack Dante leg: mDNSResponder.exe UDP inbound",
    "dstack Dante leg: mDNSResponder.exe UDP outbound",
    "dstack Dante leg: mDNSResponder.exe (x86) UDP inbound",
    "dstack Dante leg: mDNSResponder.exe (x86) UDP outbound",
];

/// #401: the rule sets [`DANTE_LEG_GROUP`] may hold, by name, the current
/// one first (a group equally close to two sets is told against the first).
pub const DANTE_LEG_RULE_SETS: &[&[&str]] =
    &[&DANTE_LEG_RULE_NAMES, &DANTE_LEG_RULE_NAMES_BEFORE_0_6_295];

/// #409 (dstack#609): dstack's second group, the one that keeps NDI off the
/// Dante leg. A PC with a Dante leg that runs Arena holds it (resolume-snv
/// and songs-snv since 17.12.2026); elsewhere it is absent. It is a group of
/// its own because [`DANTE_LEG_GROUP`] must hold exactly its set.
pub const NDI_OFF_LEG_GROUP: &str = "dstack NDI off the Dante leg";

/// The rules of [`NDI_OFF_LEG_GROUP`] by `DisplayName` (dstack's final names,
/// songplayer#409): they block Arena.exe's own mDNS (UDP 5353) on the Dante
/// adapter, so its NDI sources are announced and found on the LAN alone.
pub const NDI_OFF_LEG_RULE_NAMES: [&str; 2] = [
    "dstack NDI off the Dante leg: Arena mDNS out",
    "dstack NDI off the Dante leg: Arena mDNS in",
];

/// Which group of dstack's an enabled Block rule belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuleHome {
    /// [`DANTE_LEG_GROUP`].
    DanteLeg,
    /// #409: [`NDI_OFF_LEG_GROUP`].
    NdiOffLeg,
    /// Neither: a foreign rule.
    Outside,
}

/// The group a rule belongs to: by its `RuleGroup` or its `DisplayGroup`
/// (padding and ASCII case ignored).
pub fn rule_home(rule_group: Option<&str>, display_group: Option<&str>) -> RuleHome {
    let names = |group: &str| {
        [rule_group, display_group]
            .into_iter()
            .flatten()
            .any(|name| name.trim().eq_ignore_ascii_case(group))
    };
    if names(DANTE_LEG_GROUP) {
        RuleHome::DanteLeg
    } else if names(NDI_OFF_LEG_GROUP) {
        RuleHome::NdiOffLeg
    } else {
        RuleHome::Outside
    }
}

/// A default action's value (`MSFT_NetFirewallProfile`
/// `DefaultInboundAction` / `DefaultOutboundAction`): Allow.
pub const ACTION_ALLOW: u32 = 2;

/// A default action's value: Block.
pub const ACTION_BLOCK: u32 = 4;

/// A default action's value: not configured.
pub const ACTION_NOT_CONFIGURED: u32 = 0;

/// A profile's default actions as the active store reads them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FirewallDefaults {
    pub inbound: u32,
    pub outbound: u32,
}

impl FirewallDefaults {
    /// Both default actions Allow (the standard's item 1).
    pub fn allow(self) -> bool {
        self.inbound == ACTION_ALLOW && self.outbound == ACTION_ALLOW
    }
}

/// Which of the two accepted states the firewall is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FirewallMode {
    /// Every profile off.
    Off,
    /// #322: dstack's generic Dante-leg filter, every fact as it wants.
    #[serde(rename = "dante_leg")]
    DanteLeg,
    /// Neither: the problems say why.
    Other,
}

/// A default action in Slovak.
pub fn action_sk(action: u32) -> String {
    match action {
        ACTION_ALLOW => "povoliť".to_string(),
        ACTION_BLOCK => "blokovať".to_string(),
        ACTION_NOT_CONFIGURED => "nenastavené".to_string(),
        other => format!("hodnota {other}"),
    }
}

/// How a group differs from dstack's rules, for a problem text: each part
/// only when there is one.
pub fn differences_sk(missing: &[String], unexpected: &[String]) -> String {
    let mut text = String::new();
    if !missing.is_empty() {
        text += &format!("; chýbajúce pravidlá: {}", names_sk(missing));
    }
    if !unexpected.is_empty() {
        text += &format!("; pravidlá navyše: {}", names_sk(unexpected));
    }
    text
}

/// How many rule names a problem text lists before it counts the rest.
pub const NAMES_SHOWN: usize = 5;

/// Rule names for a problem text: the first [`NAMES_SHOWN`], quoted, then
/// `a ďalšie N`.
pub fn names_sk(names: &[String]) -> String {
    let shown: Vec<String> = names
        .iter()
        .take(NAMES_SHOWN)
        .map(|n| format!("„{n}“"))
        .collect();
    let rest = names.len().saturating_sub(NAMES_SHOWN);
    if rest == 0 {
        shown.join(", ")
    } else {
        format!("{} a ďalšie {rest}", shown.join(", "))
    }
}
