//! #285 (the owner, 7.11.2026: "to je vseobecne pravidlo vsade kde mame
//! nejaku sietovku"): every wired adapter of the box carries the profile, not
//! only SoundGrid's. `scripts/setup-prod-pc.ps1` writes these values at every
//! deploy (from the same standard file, fetched at the same dstack tag); this
//! check catches them gone BETWEEN deploys: a driver's INF deletes them at
//! install.
//!
//! Which adapters: what `GetIfTable2` lists as hardware, no filter module's
//! row, medium 802.3 (USB ones too), present and turned on: a removed or a
//! disabled adapter keeps a row (`OperStatus` 6, `AdminStatus` 2) and is left
//! out, as the script leaves it alone; a radio is another medium.
//!
//! A value in the registry is what the driver was told, never proof that it
//! obeys: a driver may hide a keyword and ignore it (resolume-snv's RTL8153
//! offers none of them), so this gates the setting, not the PHY.
//!
//! #346: what an adapter must hold is dstack's NIC standard
//! ([`nic_standard`], the pinned crate's file): its two every-NIC rules
//! (`eee`, `every_nic`: EEE, flow control and power saving off) on every
//! adapter, a keyword the driver does not offer passing (their keyword
//! lists; their display-name pattern is not read yet), and on the adapter
//! that carries a Dante leg the entry matching its hardware id (values and
//! driver). A Realtek adapter there with no entry fails. SongPlayer's own
//! rule is only [`PNP_CAPABILITIES`] (#285: Windows never turns an adapter
//! off).

use dstack::lso::DriverFacts;
use dstack::lso::standard::driver_file;
use sp_core::prod_env::EnvProblem;
use sp_core::prod_env::Unreadable;
use sp_core::prod_env::audio::{WiredNicView, WiredValueView, nic_label};

use super::{
    DEVICE_ENUM, IfRow, RegValue, RegistryRead, SERVICES, class_instance, reading_of, text_of,
};
use crate::prod_env::audio::{NDIS_DEVICE_DISABLE_PM, Reading};

#[path = "prod_env_nic_standard.rs"]
pub mod nic_standard;

use nic_standard::{DriverCheck, EntryValue, NicStandard, Want};

/// `NDIS_PHYSICAL_MEDIUM`'s `NdisPhysicalMedium802_3`.
pub const MEDIUM_802_3: i32 = 14;

/// `IF_TYPE_ETHERNET_CSMACD`: what the script's `MediaType` 802.3 is.
pub const IF_TYPE_ETHERNET: u32 = 6;

/// How a value is judged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rule {
    /// [`PNP_CAPABILITIES`]: [`NDIS_DEVICE_DISABLE_PM`] set.
    PnP,
    /// dstack's every-NIC rules (`eee`, `every_nic`), on every adapter,
    /// with the matched entry's own value when it names the keyword too
    /// (dstack#551: on a Dante leg, where SongPlayer judges the entry, the
    /// value must hold both and the ENTRY's absent decides an absent one).
    Every(&'static Want, Option<&'static Want>),
    /// The matched entry's value: judged only on an adapter that carries a
    /// Dante leg ([`judged`]).
    Leg(&'static Want),
}

impl Rule {
    /// The entry's value judged beside an every-NIC rule: only on a
    /// Dante leg, the one adapter SongPlayer judges an entry on.
    fn entry_on(self, on_leg: bool) -> Option<&'static Want> {
        match self {
            Rule::Every(_, entry) if on_leg => entry,
            _ => None,
        }
    }

    /// A keyword with no value written passes (dstack#551: absent = no
    /// value written; the entry's absent decides where it is judged).
    fn absent_passes(self, on_leg: bool) -> bool {
        match (self, self.entry_on(on_leg)) {
            (_, Some(entry)) => entry.absent_passes,
            (Rule::PnP, None) => false,
            (Rule::Every(want, _) | Rule::Leg(want), None) => want.absent_passes,
        }
    }

    /// Whether a value read as `text` holds: either FAIL fails.
    fn holds(self, text: &str, on_leg: bool) -> bool {
        let own = match self {
            Rule::PnP => text
                .parse::<u32>()
                .is_ok_and(|n| (n & NDIS_DEVICE_DISABLE_PM) != 0),
            Rule::Every(want, _) | Rule::Leg(want) => want.holds(text),
        };
        own && self.entry_on(on_leg).is_none_or(|entry| entry.holds(text))
    }
}

/// Whether an adapter carries a Dante leg: its connection name is one of
/// `carriers` (`network::leg_carriers`; trimmed, ASCII case ignored).
pub fn carries_a_leg(nic: &WiredNicFacts, carriers: &[String]) -> bool {
    nic.name.as_deref().is_some_and(|name| {
        carriers
            .iter()
            .any(|c| c.trim().eq_ignore_ascii_case(name.trim()))
    })
}

/// Whether a value is judged on an adapter: the entry's values only on one
/// that carries a Dante leg (#255), every other value everywhere.
pub fn judged(nic: &WiredNicFacts, value: &WiredValue, carriers: &[String]) -> bool {
    !matches!(value.rule, Rule::Leg(_)) || carries_a_leg(nic, carriers)
}

/// Whether the driver offers a keyword, from its `Ndi\Params` subkeys
/// (`None`: not read, taken as offered).
fn offered_by(params: Option<&[String]>, keyword: &str) -> bool {
    params.is_none_or(|names| names.iter().any(|n| n.trim().eq_ignore_ascii_case(keyword)))
}

/// "Allow the computer to turn off this device": must carry
/// [`NDIS_DEVICE_DISABLE_PM`]; no value means 0.
pub const PNP_CAPABILITIES: &str = "PnPCapabilities";

/// One value as read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WiredValue {
    pub keyword: &'static str,
    pub value: Reading<String>,
    /// #255: the adapter's driver offers it (its class key's `Ndi\Params`
    /// lists it); read for an entry's values only ([`Rule::Leg`]), `true`
    /// for the rest (written to the class key whether offered or not) and
    /// when the list could not be read. #337: one the driver does not offer
    /// is [`Verdict::NotOffered`], whatever the registry holds, unless the
    /// standard lets the keyword be absent. `false` only for a
    /// [`Rule::Leg`] value, judged only on a Dante leg ([`judged`]), where
    /// it names the driver ([`EnvProblem::DanteNicDriverOld`]).
    pub offered: bool,
    pub rule: Rule,
}

/// One wired adapter as read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WiredNicFacts {
    pub guid: String,
    pub name: Option<String>,
    pub description: Option<String>,
    /// Its device instance id (the class instance's `DeviceInstanceID`, else
    /// the connection's `PnPInstanceId`); `None`: neither names one, so
    /// which entry of the standard applies is not known (unreadable).
    pub device: Option<String>,
    /// Empty: its instance in the network class was not found.
    pub values: Vec<WiredValue>,
    /// #346: what dstack's driver verdict reads (the device instance id as
    /// the hardware id: an entry matches it by prefix).
    pub driver: DriverFacts,
    /// A driver fact could not be read (why: the read errors); judged as
    /// unreadable only on a Dante leg, where the driver is judged.
    pub driver_unread: bool,
}

impl WiredNicFacts {
    /// The adapter's name for the operator.
    pub fn label(&self) -> String {
        nic_label(
            self.name.as_deref(),
            self.description.as_deref(),
            &self.guid,
        )
    }
}

/// One value's verdict.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Holds,
    /// Not the production value: as read.
    Wrong(String),
    /// A value the adapter must have is not there.
    Missing,
    /// #337: the driver does not declare the keyword, so nothing shows it
    /// reads it: a value left in the registry by a newer driver is no
    /// evidence of the standard's value (not measured on 11.4.211.2022).
    NotOffered,
    Unread,
}

/// A value's verdict on an adapter (`on_leg`: it carries a Dante leg).
/// Absent holds only where the standard says `absent: pass`; one the
/// driver does not offer is never judged by what the registry holds (it
/// holds as absent there, else it names the driver).
pub fn verdict(value: &WiredValue, on_leg: bool) -> Verdict {
    let absent_passes = value.rule.absent_passes(on_leg);
    let text = match &value.value {
        Reading::Unread => return Verdict::Unread,
        _ if !value.offered && absent_passes => return Verdict::Holds,
        _ if !value.offered => return Verdict::NotOffered,
        Reading::Absent if absent_passes => return Verdict::Holds,
        Reading::Absent => return Verdict::Missing,
        Reading::Value(text) => text.trim(),
    };
    if value.rule.holds(text, on_leg) {
        Verdict::Holds
    } else {
        Verdict::Wrong(text.to_string())
    }
}

/// Whether a row is a wired adapter of its own, in use: present and turned
/// on. A removed adapter's row (not present) and a disabled one carry no
/// traffic, and `setup-prod-pc` leaves both alone (`Not Present`,
/// `Disabled`).
pub fn is_wired(row: &IfRow) -> bool {
    row.present && row.enabled && row.hardware && !row.filter && row.if_type == IF_TYPE_ETHERNET
}

/// One adapter's values. What cannot be read stays unread, and says why.
fn wired_nic(reg: &dyn RegistryRead, guid: &str, errors: &mut Vec<String>) -> WiredNicFacts {
    let connection = format!(r"{}\{guid}\Connection", super::NET_CONNECTIONS);
    let mut nic = WiredNicFacts {
        guid: guid.to_string(),
        name: text_of(reg.value(&connection, "Name")),
        ..WiredNicFacts::default()
    };
    let Some(key) = class_instance(reg, guid, errors) else {
        return nic;
    };
    nic.description = text_of(reg.value(&key, "DriverDesc"));
    nic.device = text_of(reg.value(&key, "DeviceInstanceID"))
        .or_else(|| text_of(reg.value(&connection, "PnPInstanceId")));
    if nic.device.is_none() {
        errors.push(format!(
            "the network adapter {guid} names no device instance"
        ));
    }
    let standard = match nic_standard::embedded() {
        Ok(standard) => standard,
        Err(why) => {
            errors.push(format!("dstack's NIC standard could not be read: {why}"));
            return nic;
        }
    };
    nic.driver.hardware_id = hardware_id(reg, &key, &mut nic, errors);
    let entry = nic
        .driver
        .hardware_id
        .as_deref()
        .and_then(|h| standard.values_for(h));
    let params = entry
        .is_some_and(|values| !values.is_empty())
        .then(|| reg.subkeys(&format!(r"{key}\Ndi\Params")).ok())
        .flatten();
    nic.values = rules(standard, entry.unwrap_or(&[]))
        .into_iter()
        .map(|(keyword, rule)| WiredValue {
            keyword,
            rule,
            offered: !matches!(rule, Rule::Leg(_)) || offered_by(params.as_deref(), keyword),
            value: value_of(reg, &key, keyword, rule).unwrap_or_else(|code| {
                errors.push(format!(
                    "the network adapter {guid}'s {keyword} could not be read (error {code})"
                ));
                Reading::Unread
            }),
        })
        .collect();
    driver_facts(reg, &key, &mut nic, errors);
    nic
}

/// The values an adapter is judged on, in order: the every-NIC rules'
/// keywords (each once), [`PNP_CAPABILITIES`], then the matched entry's
/// values not listed yet. A keyword both an entry and an every-NIC rule name
/// is ONE value judged by both (dstack#551, standard version 13): the
/// every-NIC rule everywhere, and on a Dante leg the entry beside it, whose
/// absent decides a keyword with no value written.
fn rules(
    standard: &'static NicStandard,
    entry: &'static [EntryValue],
) -> Vec<(&'static str, Rule)> {
    let mut rules: Vec<(&'static str, Rule)> = Vec::new();
    let listed =
        |rules: &[(&str, Rule)], k: &str| rules.iter().any(|(r, _)| r.eq_ignore_ascii_case(k));
    let named = |k: &str| {
        entry
            .iter()
            .find(|v| v.keyword.eq_ignore_ascii_case(k))
            .map(|v| &v.want)
    };
    for v in standard.wired() {
        if !listed(&rules, &v.keyword) {
            rules.push((v.keyword.as_str(), Rule::Every(&v.want, named(&v.keyword))));
        }
    }
    rules.push((PNP_CAPABILITIES, Rule::PnP));
    for v in entry {
        if !listed(&rules, &v.keyword) {
            rules.push((v.keyword.as_str(), Rule::Leg(&v.want)));
        }
    }
    rules
}

/// A keyword's value in the adapter's class key. An every-NIC keyword
/// with none there is judged by the default its driver declares
/// (`Ndi\Params\<keyword>\default`), as dstack's checker judges it: a
/// driver that defaults EEE on fails even with nothing written. Absent
/// passes only when the driver declares no such keyword.
fn value_of(
    reg: &dyn RegistryRead,
    key: &str,
    keyword: &str,
    rule: Rule,
) -> Result<Reading<String>, u32> {
    let value = reading_of(reg.value(key, keyword))?;
    if value != Reading::Absent || !matches!(rule, Rule::Every(..)) {
        return Ok(value);
    }
    reading_of(reg.value(&format!(r"{key}\Ndi\Params\{keyword}"), "default"))
}

/// The device's first hardware id, as dstack's checkers read it and its
/// entries match it: `Enum\<device>\HardwareID`'s first entry, else the
/// class key's `MatchingDeviceId`, else the device instance id (a PCI or USB
/// instance id starts with its hardware id; a software adapter's,
/// `ROOT\NET\0000`, does not, which is why the instance is the last
/// resort). Only the FIRST entry counts, as dstack's checker takes it (a
/// blank one reads as none). One that cannot be read marks the driver
/// unread.
fn hardware_id(
    reg: &dyn RegistryRead,
    key: &str,
    nic: &mut WiredNicFacts,
    errors: &mut Vec<String>,
) -> Option<String> {
    let device = nic.device.clone()?;
    let mut read = |key: &str, name: &str| match reg.value(key, name) {
        RegValue::Multi(ids) => ids
            .first()
            .map(|id| id.trim().to_string())
            .filter(|id| !id.is_empty()),
        RegValue::Failed(code) => {
            errors.push(format!(
                "the network adapter {}'s {name} could not be read (error {code})",
                nic.guid
            ));
            nic.driver_unread = true;
            None
        }
        value => text_of(value),
    };
    read(&format!(r"{DEVICE_ENUM}\{device}"), "HardwareID")
        .or_else(|| read(key, "MatchingDeviceId"))
        .or(Some(device))
}

/// The adapter's driver as dstack's verdict reads it: the class key's
/// `ProviderName`, `DriverVersion` and `DriverDesc`, its hardware id
/// ([`hardware_id`]), and the file its service loads (`Enum\<device>\Service`,
/// then that service's `ImagePath`). A value that cannot be read marks the
/// driver unread, never a wrong driver.
fn driver_facts(
    reg: &dyn RegistryRead,
    key: &str,
    nic: &mut WiredNicFacts,
    errors: &mut Vec<String>,
) {
    let guid = nic.guid.clone();
    let mut unread = false;
    let mut text = |key: &str, name: &str| match reg.value(key, name) {
        RegValue::Failed(code) => {
            errors.push(format!(
                "the network adapter {guid}'s {name} could not be read (error {code})"
            ));
            unread = true;
            None
        }
        value => text_of(value),
    };
    let provider = text(key, "ProviderName");
    let version = text(key, "DriverVersion");
    let service = nic
        .device
        .as_deref()
        .and_then(|device| text(&format!(r"{DEVICE_ENUM}\{device}"), "Service"));
    let file = service.map(|service| {
        let image = text(&format!(r"{SERVICES}\{service}"), "ImagePath");
        driver_file(&service, image.as_deref())
    });
    nic.driver_unread |= unread;
    nic.driver = DriverFacts {
        provider,
        hardware_id: nic.driver.hardware_id.clone(),
        file,
        version,
        description: nic.description.clone(),
    };
}

/// Every wired adapter, by GUID (a stable order: a change of problems is
/// logged). `None`: the interfaces could not be listed (why: `errors`).
pub fn wired_nics(
    reg: &dyn RegistryRead,
    adapters: &Result<Vec<IfRow>, u32>,
    errors: &mut Vec<String>,
) -> Option<Vec<WiredNicFacts>> {
    let rows = match adapters {
        Ok(rows) => rows,
        Err(code) => {
            errors.push(format!(
                "the wired adapters could not be listed (error {code})"
            ));
            return None;
        }
    };
    let mut guids: Vec<&str> = rows
        .iter()
        .filter(|r| is_wired(r))
        .map(|r| r.guid.as_str())
        .collect();
    guids.sort_unstable();
    guids.dedup();
    Some(
        guids
            .into_iter()
            .map(|guid| wired_nic(reg, guid, errors))
            .collect(),
    )
}

/// The driver problem of an adapter that carries a Dante leg (#337 /
/// #346), at most one: the standard's verdict on its driver. A standard
/// driver that does not offer a keyword is named by that keyword
/// ([`EnvProblem::WiredNicNotOffered`]), never as a driver to install.
fn driver_problem(nic: &WiredNicFacts) -> Option<EnvProblem> {
    let standard = nic_standard::embedded().ok()?;
    let name = nic.label();
    match standard.driver(&nic.driver) {
        DriverCheck::NotStandard { wanted } => {
            Some(EnvProblem::DanteNicDriverOld { nic: name, wanted })
        }
        DriverCheck::NoEntry => Some(EnvProblem::DanteNicNoStandard { nic: name }),
        DriverCheck::Holds => None,
    }
}

/// #346: the negotiated link the entry of the wired adapter named `name`
/// wants (`link:speed`, `link:duplex`), by its hardware id; `None` when no
/// adapter of that name was read, its hardware id is unknown, or no entry
/// matches it.
pub fn link_wants(nics: &Option<Vec<WiredNicFacts>>, name: &str) -> Option<&'static [EntryValue]> {
    let nic = nics.as_ref()?.iter().find(|n| {
        n.name
            .as_deref()
            .is_some_and(|n| n.trim().eq_ignore_ascii_case(name.trim()))
    })?;
    let hardware_id = nic.driver.hardware_id.as_deref()?;
    nic_standard::embedded().ok()?.link_for(hardware_id)
}

/// Whether an adapter cannot be judged: no class instance, no device, a
/// value unread, or (on a Dante leg, where the driver is judged) a driver
/// fact unread.
fn unreadable(nic: &WiredNicFacts, verdicts: &[Verdict], on_leg: bool) -> bool {
    nic.values.is_empty()
        || nic.device.is_none()
        || verdicts.contains(&Verdict::Unread)
        || (on_leg && nic.driver_unread)
}

/// The problems, leaving out each `(guid, keyword)` another check already
/// judges on that adapter (the SoundGrid adapter's own settings), so one
/// wrong value is named once, and each value not [`judged`] there (an
/// entry's off the adapters in `carriers`). #337 / #346: on an adapter in
/// `carriers` the driver is judged against the standard, named once.
pub fn problems_besides(
    nics: &Option<Vec<WiredNicFacts>>,
    elsewhere: &[(String, String)],
    carriers: &[String],
) -> Vec<EnvProblem> {
    let Some(nics) = nics else {
        return vec![EnvProblem::Unreadable(Unreadable::WiredNics)];
    };
    let mut problems = Vec::new();
    for nic in nics {
        let name = nic.label();
        let on_leg = carries_a_leg(nic, carriers);
        let verdicts: Vec<(&str, Verdict)> = nic
            .values
            .iter()
            .filter(|v| judged(nic, v, carriers))
            .map(|v| (v.keyword, verdict(v, on_leg)))
            .collect();
        let only: Vec<Verdict> = verdicts.iter().map(|(_, v)| v.clone()).collect();
        let mut driver_named = false;
        if unreadable(nic, &only, on_leg) {
            problems.push(EnvProblem::WiredNicUnreadable { nic: name.clone() });
        } else if on_leg && let Some(driver) = driver_problem(nic) {
            problems.push(driver);
            driver_named = true;
        }
        for (keyword, verdict) in verdicts {
            let judged_elsewhere = elsewhere
                .iter()
                .any(|(g, k)| g.eq_ignore_ascii_case(&nic.guid) && k.eq_ignore_ascii_case(keyword));
            if judged_elsewhere {
                continue;
            }
            let value = match verdict {
                Verdict::Wrong(value) => Some(value),
                Verdict::Missing => None,
                // A driver not the standard's explains it (named above).
                Verdict::NotOffered if !driver_named => {
                    problems.push(EnvProblem::WiredNicNotOffered {
                        nic: name.clone(),
                        keyword: keyword.to_string(),
                    });
                    continue;
                }
                Verdict::Holds | Verdict::Unread | Verdict::NotOffered => continue,
            };
            problems.push(EnvProblem::WiredNicValue {
                nic: name.clone(),
                keyword: keyword.to_string(),
                value,
            });
        }
    }
    problems
}

/// One adapter on the status: the values [`judged`] there (`carriers`).
/// `ok` is `None` while anything is unread; on a Dante leg it also needs
/// the standard's driver.
pub fn view_on(nic: &WiredNicFacts, carriers: &[String]) -> WiredNicView {
    let on_leg = carries_a_leg(nic, carriers);
    let shown: Vec<&WiredValue> = nic
        .values
        .iter()
        .filter(|v| judged(nic, v, carriers))
        .collect();
    let verdicts: Vec<Verdict> = shown.iter().map(|v| verdict(v, on_leg)).collect();
    let ok = if unreadable(nic, &verdicts, on_leg) {
        None
    } else {
        let driver_holds = !on_leg || driver_problem(nic).is_none();
        Some(driver_holds && verdicts.iter().all(|v| *v == Verdict::Holds))
    };
    WiredNicView {
        guid: nic.guid.clone(),
        name: nic.name.clone(),
        description: nic.description.clone(),
        values: shown
            .iter()
            .zip(verdicts)
            .map(|(v, verdict)| WiredValueView {
                keyword: v.keyword.to_string(),
                value: v.value.value(),
                ok: match verdict {
                    Verdict::Holds => Some(true),
                    Verdict::Wrong(_) | Verdict::Missing | Verdict::NotOffered => Some(false),
                    Verdict::Unread => None,
                },
            })
            .collect(),
        ok,
    }
}

/// A wired adapter whose every value holds (the tests' fixture): an Intel
/// adapter, which no entry of the standard judges.
#[cfg(test)]
pub fn example(guid: &str, name: &str) -> WiredNicFacts {
    let device = r"PCI\VEN_8086&DEV_15F3&SUBSYS_00008086\3&11583659&0&E0";
    let mut nic = WiredNicFacts {
        guid: guid.to_string(),
        name: Some(name.to_string()),
        device: Some(device.to_string()),
        ..WiredNicFacts::default()
    };
    nic.driver.hardware_id = nic.device.clone();
    let standard = nic_standard::embedded().expect("the standard parses");
    nic.values = rules(standard, &[])
        .into_iter()
        .map(|(keyword, rule)| WiredValue {
            keyword,
            rule,
            value: Reading::Value(if rule == Rule::PnP { "24" } else { "0" }.to_string()),
            offered: true,
        })
        .collect();
    nic
}

#[cfg(test)]
#[path = "prod_env_audio_wired_tests.rs"]
mod tests;
