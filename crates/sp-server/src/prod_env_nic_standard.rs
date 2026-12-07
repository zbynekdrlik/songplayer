//! #346 (the owner, 20.11.2026: one Realtek NIC standard for every
//! project, not one per project): what a wired adapter must hold is read
//! from dstack's published NIC standard (`docs/nic-standard.json`, dstack
//! #465), embedded in the pinned `dstack` crate as
//! [`dstack::lso::standard::FILE`]. One source, one pin: a change of the
//! standard reaches SongPlayer by the tag bump in `crates/sp-server/Cargo.toml`,
//! together with the Dante crates.
//!
//! dstack's own [`standard::Standard`] parses the entries' match and driver
//! rule (and [`dstack::lso::driver_verdict`] judges a driver as dstack's
//! checkers do) and the two every-NIC rules (`eee`, `every_nic`, dstack
//! v0.6.251, standard version 10); an entry's `values[]` are not in it, so
//! this module parses them from the same text and finds an entry through
//! dstack's [`standard::Standard::windows_entry`].
//!
//! Judged from an entry (`tools/windows/nic-standard-check.ps1`'s rules):
//! `compare` equals (any case) / bits / contains, `absent: pass`, every
//! status but `report` (an `open` value is the standard's value until its
//! measurement decides). Left out: the `low_latency` profile (SongPlayer's
//! PCs run the normal one) and the every-NIC rules' display-name pattern (a
//! keyword outside their lists judged by the driver's display name: no
//! `Ndi\Params` description is read yet). The negotiated link
//! (`link:speed`, `link:duplex`) is no registry value: [`NicStandard::link_for`]
//! gives it to the two-network check, which reads it from WMI.

use std::sync::OnceLock;

use dstack::lso::standard;
use dstack::lso::{DriverFacts, DriverVerdict, driver_verdict};
use serde::Deserialize;

/// How an entry's value is compared (the file's `compare`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compare {
    /// The value is one of the expected ones (trimmed, any case).
    Equals,
    /// Every bit of an expected decimal number is set in the value.
    Bits,
    /// The value holds the expected text (any case).
    Contains,
}

/// What one keyword must hold.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Want {
    /// Any of these passes.
    pub expected: Vec<String>,
    pub compare: Compare,
    /// A driver without the keyword (no registry value) passes.
    pub absent_passes: bool,
}

impl Want {
    /// Whether a value read as `text` holds.
    pub fn holds(&self, text: &str) -> bool {
        let text = text.trim();
        self.expected.iter().any(|want| {
            let want = want.trim();
            match self.compare {
                Compare::Equals => text.eq_ignore_ascii_case(want),
                Compare::Contains => text
                    .to_ascii_lowercase()
                    .contains(&want.to_ascii_lowercase()),
                Compare::Bits => match (text.parse::<u64>(), want.parse::<u64>()) {
                    (Ok(value), Ok(bits)) => value & bits == bits,
                    _ => false,
                },
            }
        })
    }
}

/// One keyword an entry judges.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntryValue {
    pub keyword: String,
    pub want: Want,
}

/// The standard as the gate reads it.
#[derive(Debug)]
pub struct NicStandard {
    /// dstack's own parse: the entries' match and driver rule.
    dstack: standard::Standard,
    /// Each entry's judged registry values, by entry id.
    values: Vec<(String, Vec<EntryValue>)>,
    /// Each entry's negotiated link values (`link:speed`, `link:duplex`),
    /// by entry id.
    links: Vec<(String, Vec<EntryValue>)>,
    /// The two every-NIC rules (`eee`, then `every_nic`): each Windows
    /// keyword at a value in its rule's `off` list; a keyword the driver
    /// does not offer passes (absent passes).
    wired: Vec<EntryValue>,
}

#[derive(Deserialize)]
struct FileShape {
    adapters: Vec<FileEntry>,
}

#[derive(Deserialize)]
struct FileEntry {
    id: String,
    os: String,
    #[serde(default)]
    values: Vec<FileValue>,
}

#[derive(Deserialize)]
struct FileValue {
    key: String,
    expected: Option<Expected>,
    compare: Option<String>,
    absent: Option<String>,
    status: Option<String>,
    profile: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Expected {
    One(String),
    Any(Vec<String>),
}

/// The prefix of an entry's negotiated-link keys (`link:speed`,
/// `link:duplex`).
pub const LINK: &str = "link:";

/// A value the gate judges, or `None` for one it leaves out (above).
fn judged(value: FileValue) -> Result<Option<EntryValue>, String> {
    let status = value.status.as_deref().unwrap_or("settled");
    let profile = value.profile.as_deref().unwrap_or("normal");
    if status == "report" || profile != "normal" {
        return Ok(None);
    }
    let compare = match value.compare.as_deref().unwrap_or("equals") {
        "equals" => Compare::Equals,
        "bits" => Compare::Bits,
        "contains" => Compare::Contains,
        other => return Err(format!("{}: unknown compare {other:?}", value.key)),
    };
    let expected = match value.expected {
        Some(Expected::One(one)) => vec![one],
        Some(Expected::Any(any)) if !any.is_empty() => any,
        _ => return Err(format!("{}: no expected value", value.key)),
    };
    let absent_passes = match value.absent.as_deref().unwrap_or("fail") {
        "fail" => false,
        "pass" => true,
        other => return Err(format!("{}: unknown absent {other:?}", value.key)),
    };
    Ok(Some(EntryValue {
        keyword: value.key,
        want: Want {
            expected,
            compare,
            absent_passes,
        },
    }))
}

impl NicStandard {
    /// The standard from the file's text; an error names what it could not
    /// read (a shape the gate does not know is never read as "nothing").
    pub fn parse(text: &str) -> Result<Self, String> {
        let dstack = standard::Standard::parse(text).map_err(|e| e.to_string())?;
        let shape: FileShape = serde_json::from_str(text).map_err(|e| e.to_string())?;
        let mut values = Vec::new();
        let mut links = Vec::new();
        for entry in shape.adapters.into_iter().filter(|e| e.os == "windows") {
            let (mut registry, mut link) = (Vec::new(), Vec::new());
            for value in entry.values {
                match judged(value).map_err(|e| format!("{}: {e}", entry.id))? {
                    Some(v) if v.keyword.starts_with(LINK) => link.push(v),
                    Some(v) => registry.push(v),
                    None => {}
                }
            }
            links.push((entry.id.clone(), link));
            values.push((entry.id, registry));
        }
        let wired = [&dstack.eee, &dstack.every_nic]
            .into_iter()
            .flat_map(|rule| {
                rule.windows.keywords.iter().map(|keyword| EntryValue {
                    keyword: keyword.clone(),
                    want: Want {
                        expected: rule.windows.off.clone(),
                        compare: Compare::Equals,
                        absent_passes: true,
                    },
                })
            })
            .collect();
        Ok(Self {
            dstack,
            values,
            links,
            wired,
        })
    }

    /// The negotiated link the entry matching `hardware_id` wants
    /// (`link:speed`, `link:duplex`; `None`: no entry).
    pub fn link_for(&self, hardware_id: &str) -> Option<&[EntryValue]> {
        let entry = self.dstack.windows_entry(hardware_id)?;
        self.links
            .iter()
            .find(|(id, _)| *id == entry.id)
            .map(|(_, values)| values.as_slice())
    }

    /// The values the entry matching `hardware_id` judges (`None`: no
    /// entry; an entry with no values, the Realtek VLAN adapter's, gives
    /// an empty list).
    pub fn values_for(&self, hardware_id: &str) -> Option<&[EntryValue]> {
        let entry = self.dstack.windows_entry(hardware_id)?;
        self.values
            .iter()
            .find(|(id, _)| *id == entry.id)
            .map(|(_, values)| values.as_slice())
    }

    /// The every-NIC rules' keywords (`eee`'s, then `every_nic`'s: dstack's
    /// [`standard::Standard::wired_windows_keywords`] order).
    pub fn wired(&self) -> &[EntryValue] {
        &self.wired
    }

    /// The driver judged against the standard (dstack's own verdict).
    pub fn driver(&self, facts: &DriverFacts) -> DriverCheck {
        match driver_verdict(&self.dstack, facts) {
            DriverVerdict::Standard(_) | DriverVerdict::Other => DriverCheck::Holds,
            DriverVerdict::Bad(entry, _)
            | DriverVerdict::File(entry)
            | DriverVerdict::Old(entry) => DriverCheck::NotStandard {
                wanted: wanted_sk(entry),
            },
            DriverVerdict::Unknown => DriverCheck::NoEntry,
        }
    }

    /// The driver the entry matching `hardware_id` allows, for the
    /// operator (`None`: no entry).
    pub fn wanted_driver(&self, hardware_id: &str) -> Option<String> {
        self.dstack.windows_entry(hardware_id).map(wanted_sk)
    }
}

/// The driver verdict on an adapter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DriverCheck {
    /// The standard's driver, or an adapter the standard does not judge
    /// (another vendor's).
    Holds,
    /// A Realtek adapter on a driver the entry does not allow (another
    /// file, under its minimum, one named bad, or no version read).
    NotStandard { wanted: String },
    /// A Realtek adapter the standard has no entry for: it fails until
    /// dstack measures it and adds one (the file's scope).
    NoEntry,
}

/// The entry's allowed drivers in Slovak: `rtucx22x64.sys 11.19.602.2025
/// alebo novší / rtu56cx22x64.sys 1156.22.113.2026 alebo novší`.
fn wanted_sk(entry: &standard::Entry) -> String {
    let allowed: Vec<String> = entry
        .driver
        .allowed
        .iter()
        .map(|a| match &a.min_version {
            Some(min) => format!("{} {min} alebo novší", a.file),
            None => a.file.clone(),
        })
        .collect();
    format!("ovládač {} ({})", allowed.join(" / "), entry.chip)
}

/// The pinned crate's standard, parsed once; `Err` only when the file does
/// not parse, which a test rules out.
pub fn embedded() -> Result<&'static NicStandard, &'static str> {
    static PARSED: OnceLock<Result<NicStandard, String>> = OnceLock::new();
    PARSED
        .get_or_init(|| NicStandard::parse(standard::FILE))
        .as_ref()
        .map_err(String::as_str)
}

#[cfg(test)]
#[path = "prod_env_nic_standard_tests.rs"]
mod tests;
