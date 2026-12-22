//! #233: SongPlayer's program audio outputs — ONE list (`audio_outputs`
//! setting) of destinations, each in the transport it supports, and the audio
//! network's sample rate (`audio_network_rate`). WASM-safe: the dashboard
//! edits these types and runs the same validation the server runs on a
//! settings PATCH (`sp-server` `playback/audio_out_config.rs`).
//!
//! An entry is built with [`OutputEntry::vban`] / [`OutputEntry::asio`] or by
//! the server's parser, never by a struct literal elsewhere, so a new
//! transport's field touches only those places.

use std::fmt;

use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::audio_delay::{self, DEFAULT_DELAY_MS};
use crate::config::{DEFAULT_VBAN_STREAM_NAME, SETTING_AUDIO_OUTPUTS};

/// #233 ruling 4 (after release 0.74.0): the keys #210 kept its VBAN output
/// in — `vban_enabled`, `vban_stream_name`, `vban_targets` — are no settings
/// any more. Only the outputs' one-time move into the list reads them
/// (sp-server `playback::audio_out_migrate`, which deletes them once it
/// wrote the list; V32 deleted them on every box that had the list), and
/// the dashboard's save waits while they are there with no list
/// (`audio_outputs_save::migration_pending`).
pub const LEGACY_VBAN_KEYS: [&str; 3] = ["vban_enabled", "vban_stream_name", "vban_targets"];

/// The rates an output may run at, Hz (the VBAN rate indexes SongPlayer sends).
pub const SUPPORTED_RATES: [u32; 5] = [44_100, 48_000, 88_200, 96_000, 192_000];
/// The program's own rate (media is made 48 kHz offline, `normalize.rs`).
pub const PROGRAM_RATE: u32 = 48_000;
/// `audio_network_rate` when unset or unreadable.
pub const DEFAULT_NETWORK_RATE: u32 = 48_000;
pub const MAX_OUTPUTS: usize = 16;
/// VBAN entries: each is one paced MMCSS thread (#210's `VBAN_MAX_TARGETS`).
pub const MAX_VBAN_OUTPUTS: usize = 8;
/// ASIO entries: each owns one driver on its own worker thread.
pub const MAX_ASIO_OUTPUTS: usize = 4;
/// Dante entries: one device of SongPlayer's own on the network (#285).
pub const MAX_DANTE_OUTPUTS: usize = 1;
/// A Dante device name: Dante's own limit, 1 to 31 letters, digits and
/// hyphens, no hyphen at either end.
pub const MAX_DANTE_NAME_LEN: usize = 31;
/// A Windows network adapter's name (`IF_MAX_STRING_SIZE`), characters.
pub const MAX_NIC_NAME_LEN: usize = 256;
/// An ASIO driver's registry description, characters.
pub const MAX_DRIVER_NAME_LEN: usize = 128;
/// The highest ASIO output channel an entry names (0-based; shown 1-based).
pub const MAX_ASIO_CHANNEL: u32 = 511;
pub const MAX_ID_LEN: usize = 32;
pub const MAX_NAME_LEN: usize = 64;
pub const MAX_HOST_LEN: usize = 253;
pub const MAX_STREAM_NAME_LEN: usize = 16;
pub const DEFAULT_VBAN_PORT: u16 = 6980;

/// The transport of an output.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OutputType {
    Vban,
    Asio,
    Dante,
}

impl OutputType {
    /// The values `type` accepts, for an error text.
    pub const NAMES: &'static str = "vban, asio or dante";

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Vban => "vban",
            Self::Asio => "asio",
            Self::Dante => "dante",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "vban" => Some(Self::Vban),
            "asio" => Some(Self::Asio),
            "dante" => Some(Self::Dante),
            _ => None,
        }
    }
}

/// An output's rate: the network's (`audio_network_rate`) or a fixed one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RateChoice {
    #[default]
    Network,
    Fixed(u32),
}

impl Serialize for RateChoice {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Network => s.serialize_str("network"),
            Self::Fixed(hz) => s.serialize_u32(*hz),
        }
    }
}

impl<'de> Deserialize<'de> for RateChoice {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_any(RateVisitor)
    }
}

/// `"network"` or a whole number of Hz; anything else is refused.
struct RateVisitor;

impl Visitor<'_> for RateVisitor {
    type Value = RateChoice;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("\"network\" or a rate in Hz")
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<RateChoice, E> {
        match v {
            "network" => Ok(RateChoice::Network),
            _ => Err(E::custom("a rate is \"network\" or a number")),
        }
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<RateChoice, E> {
        u32::try_from(v)
            .map(RateChoice::Fixed)
            .map_err(|_| E::custom("a rate is at most 4294967295"))
    }
}

/// A VBAN destination's sample format (VBAN spec rev. 13, p. 9).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VbanSampleFormat {
    Int16,
    #[default]
    Int24,
    Float32,
}

impl VbanSampleFormat {
    /// The values `vban.format` accepts, for an error text.
    pub const NAMES: &'static str = "int16, int24 or float32";

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Int16 => "int16",
            Self::Int24 => "int24",
            Self::Float32 => "float32",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "int16" => Some(Self::Int16),
            "int24" => Some(Self::Int24),
            "float32" => Some(Self::Float32),
            _ => None,
        }
    }
}

fn default_stream_name() -> String {
    DEFAULT_VBAN_STREAM_NAME.to_string()
}

fn yes() -> bool {
    true
}

/// Where a VBAN output sends.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VbanDest {
    pub host: String,
    pub port: u16,
    #[serde(default = "default_stream_name")]
    pub stream_name: String,
    #[serde(default)]
    pub format: VbanSampleFormat,
}

/// Where an ASIO output plays: a registered driver (its registry
/// description) and its two output channels, left and right (0-based; the
/// dashboard shows them 1-based). The driver's rate, buffer and sample type
/// are the driver's own: an ASIO entry's `rate` is kept as stored, unused.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AsioDest {
    pub driver: String,
    pub channels: [u32; 2],
    /// #233 (PP's SoundGrid errors): compare what the output sends with
    /// what the driver's inputs return (a console looping the outputs back,
    /// sp-server `asio_loop.rs`). Off when absent, and written only when on,
    /// so a list stored before it reads and writes back unchanged.
    #[serde(default, skip_serializing_if = "is_false")]
    pub loop_check: bool,
}

/// A native Dante device (#285): the name it announces and where on this PC
/// it serves: the IPv4 address `ip`, or (#382) the network adapter `nic`, by
/// its Windows name, whose address the output follows. Always two TX
/// channels at the network rate.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DanteDest {
    pub device: String,
    /// With `nic` set it may be empty: it only picks one of several
    /// addresses on that adapter.
    #[serde(default)]
    pub ip: String,
    /// #382: read through [`DanteDest::nic`]. Absent in a list stored
    /// before it, and written only when set, so such a list reads and
    /// writes back unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nic: Option<String>,
    /// #334: the device's own Dante latency, whole ms; `None` = the stack's
    /// default, or what Dante Controller set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latency_ms: Option<u32>,
}

impl DanteDest {
    /// The adapter the device follows, trimmed; `None` when it is blank or
    /// not set (the device serves on `ip`).
    pub fn nic(&self) -> Option<&str> {
        self.nic.as_deref().map(str::trim).filter(|n| !n.is_empty())
    }
}

/// `skip_serializing_if` for a flag written only when it is set.
fn is_false(flag: &bool) -> bool {
    !*flag
}

/// `skip_serializing_if` for a gain written only when it is not 0 dB.
fn is_zero(db: &f64) -> bool {
    *db == 0.0
}

/// One output of the list (#403: no `Eq`, its gain is an `f64`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OutputEntry {
    pub id: String,
    pub name: String,
    #[serde(rename = "type")]
    pub kind: OutputType,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub rate: RateChoice,
    /// #289 step 4: from the stamp to the sound leaving the output device, ms
    /// ([`crate::audio_delay`]).
    #[serde(
        default = "audio_delay::default_delay_ms",
        serialize_with = "audio_delay::serialize_ms"
    )]
    pub delay_ms: f64,
    /// `delay_ms` still counts the way it did before step 4 (an ASIO / Dante
    /// entry not opened since: `playback/audio_out_seed.rs`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub hand_off_delay: bool,
    /// #403: this output's own gain, dB (−60 … +12), after the program's
    /// limiter; 0 dB when absent, and written only when not 0, so a list
    /// stored before it reads and writes back unchanged.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub gain_db: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vban: Option<VbanDest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asio: Option<AsioDest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dante: Option<DanteDest>,
}

impl OutputEntry {
    /// An enabled VBAN entry at the network rate, delay 0.
    pub fn vban(id: &str, name: &str, dest: VbanDest) -> Self {
        Self {
            id: id.to_string(),
            name: name.to_string(),
            kind: OutputType::Vban,
            enabled: true,
            rate: RateChoice::Network,
            delay_ms: 0.0,
            hand_off_delay: false,
            gain_db: 0.0,
            vban: Some(dest),
            asio: None,
            dante: None,
        }
    }

    /// An enabled ASIO entry, delay 0 (its rate is the driver's).
    pub fn asio(id: &str, name: &str, dest: AsioDest) -> Self {
        Self {
            id: id.to_string(),
            name: name.to_string(),
            kind: OutputType::Asio,
            enabled: true,
            rate: RateChoice::Network,
            delay_ms: 0.0,
            hand_off_delay: false,
            gain_db: 0.0,
            vban: None,
            asio: Some(dest),
            dante: None,
        }
    }

    /// A Dante entry at the network rate, delay 0.
    pub fn dante(id: &str, name: &str, dest: DanteDest) -> Self {
        Self {
            id: id.to_string(),
            name: name.to_string(),
            kind: OutputType::Dante,
            enabled: true,
            rate: RateChoice::Network,
            delay_ms: 0.0,
            hand_off_delay: false,
            gain_db: 0.0,
            vban: None,
            asio: None,
            dante: Some(dest),
        }
    }
}

/// What is wrong with one field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    Empty,
    TooLong,
    BadCharacters,
    Duplicate,
    UnsupportedRate,
    /// #289 step 4: a delay outside 0 … 2500 ms.
    DelayOutOfRange,
    /// #334: a Dante latency outside 6 … 100 ms.
    DanteLatencyOutOfRange,
    Missing,
    BadPort,
    OutOfRange,
    SameChannel,
    DriverTaken,
    DestinationTaken,
    BadAddress,
    /// #403: a gain outside −60 … +12 dB.
    GainOutOfRange,
}

impl Problem {
    /// What is wrong, to follow the field's name.
    pub fn text(self) -> &'static str {
        match self {
            Self::Empty => "is empty",
            Self::TooLong => "is too long",
            Self::BadCharacters => "has a character that is not allowed",
            Self::Duplicate => "is used by an earlier entry",
            Self::UnsupportedRate => "must be \"network\" or 44100, 48000, 88200, 96000 or 192000",
            Self::DelayOutOfRange => audio_delay::RANGE_EN,
            Self::DanteLatencyOutOfRange => audio_delay::DANTE_RANGE_EN,
            Self::Missing => "is missing",
            Self::BadAddress => "must be an IPv4 address of this PC",
            Self::GainOutOfRange => "must be a number from -60 to +12 dB",
            Self::BadPort => "must be 1-65535",
            Self::OutOfRange => "must be 0-511",
            Self::SameChannel => "must name two different channels",
            Self::DriverTaken => {
                "is already used by an earlier ASIO entry (a driver takes one client)"
            }
            Self::DestinationTaken => {
                "is already used by an earlier VBAN entry (the same host, port and stream name)"
            }
        }
    }

    fn sk(self) -> &'static str {
        match self {
            Self::Empty => "je prázdne",
            Self::TooLong => "je príliš dlhé",
            Self::BadCharacters => "obsahuje nepovolený znak",
            Self::Duplicate => "má rovnakú hodnotu ako iný výstup",
            Self::UnsupportedRate => {
                "musí byť podľa siete alebo 44100, 48000, 88200, 96000 či 192000 Hz"
            }
            Self::DelayOutOfRange => audio_delay::RANGE_SK,
            Self::DanteLatencyOutOfRange => audio_delay::DANTE_RANGE_SK,
            Self::Missing => "chýba",
            Self::BadAddress => "musí byť IPv4 adresa tohto počítača",
            Self::GainOutOfRange => crate::output_gain::RANGE_SK,
            Self::BadPort => "musí byť 1 až 65535",
            // The dashboard shows the channels 1-based.
            Self::OutOfRange => "musí byť 1 až 512",
            Self::SameChannel => "musí obsahovať dva rôzne kanály",
            Self::DriverTaken => "je už použité iným výstupom ASIO (ovládač berie jedného klienta)",
            Self::DestinationTaken => {
                "je už použité iným výstupom VBAN (rovnaký cieľ, port aj názov streamu)"
            }
        }
    }
}

/// The Slovak name of a field, for the dashboard (shown as `pole „…“`, so
/// every problem text agrees with the neuter "pole"); an unknown field as it is.
pub(crate) fn field_sk(field: &'static str) -> &'static str {
    match field {
        "id" => "identifikátor",
        "name" => "názov",
        "rate" => "frekvencia",
        "delay_ms" => "oneskorenie",
        "gain_db" => "zisk",
        "vban" => "nastavenie VBAN",
        "vban.host" => "cieľ",
        "vban.port" => "port",
        "vban.stream_name" => "názov streamu",
        "asio" => "nastavenie ASIO",
        "asio.driver" => "ovládač",
        "asio.channels" => "kanály",
        "dante.nic" => "sieťový adaptér",
        "dante.latency_ms" => "latencia Dante",
        _ => field,
    }
}

/// One entry's first problem.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntryError {
    /// 0-based; shown 1-based.
    pub index: usize,
    pub id: String,
    pub field: &'static str,
    pub problem: Problem,
}

impl fmt::Display for EntryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "entry {} (id {}): {} {}",
            self.index + 1,
            shown_id(&self.id),
            self.field,
            self.problem.text()
        )
    }
}

/// Why a list is refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ListError {
    TooMany {
        count: usize,
    },
    TooManyOfType {
        kind: OutputType,
        count: usize,
        max: usize,
    },
    Entry(EntryError),
}

impl fmt::Display for ListError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooMany { count } => {
                write!(
                    f,
                    "{SETTING_AUDIO_OUTPUTS} has {count} entries (at most {MAX_OUTPUTS})"
                )
            }
            Self::TooManyOfType { kind, count, max } => write!(
                f,
                "{SETTING_AUDIO_OUTPUTS} has {count} {} entries (at most {max})",
                kind.as_str()
            ),
            Self::Entry(e) => fmt::Display::fmt(e, f),
        }
    }
}

impl ListError {
    /// The same refusal in Slovak, for the dashboard.
    pub fn sk(&self) -> String {
        match self {
            Self::TooMany { count } => {
                format!("Výstupov je {count}, najviac môže byť {MAX_OUTPUTS}")
            }
            Self::TooManyOfType { kind, count, max } => format!(
                "Výstupov {} je {count}, najviac môže byť {max}",
                kind.as_str().to_uppercase()
            ),
            Self::Entry(e) => format!(
                "Výstup {} ({}): pole „{}“ {}",
                e.index + 1,
                shown_id(&e.id),
                field_sk(e.field),
                e.problem.sk()
            ),
        }
    }
}

/// An id as an error shows it: at most [`MAX_ID_LEN`] characters, each one
/// outside a-z 0-9 - shown as `?` (an error never echoes junk input).
pub fn shown_id(id: &str) -> String {
    id.chars()
        .take(MAX_ID_LEN)
        .map(|c| if id_char(c) { c } else { '?' })
        .collect()
}

fn id_char(c: char) -> bool {
    c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'
}

fn id_problem(id: &str) -> Option<Problem> {
    if id.is_empty() {
        Some(Problem::Empty)
    } else if id.len() > MAX_ID_LEN {
        Some(Problem::TooLong)
    } else if !id.chars().all(id_char) {
        Some(Problem::BadCharacters)
    } else {
        None
    }
}

fn name_problem(name: &str) -> Option<Problem> {
    if name.trim().is_empty() {
        Some(Problem::Empty)
    } else if name.chars().count() > MAX_NAME_LEN {
        Some(Problem::TooLong)
    } else if name.chars().any(char::is_control) {
        Some(Problem::BadCharacters)
    } else {
        None
    }
}

fn host_problem(host: &str) -> Option<Problem> {
    if host.is_empty() {
        Some(Problem::Empty)
    } else if host.len() > MAX_HOST_LEN {
        Some(Problem::TooLong)
    } else if !host
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b'_')
    {
        Some(Problem::BadCharacters)
    } else {
        None
    }
}

fn driver_problem(driver: &str) -> Option<Problem> {
    if driver.trim().is_empty() {
        Some(Problem::Empty)
    } else {
        label_problem(driver, MAX_DRIVER_NAME_LEN)
    }
}

/// A name Windows gave (a driver, a network adapter): at most `max`
/// characters, no control character.
fn label_problem(label: &str, max: usize) -> Option<Problem> {
    if label.chars().count() > max {
        Some(Problem::TooLong)
    } else if label.chars().any(char::is_control) {
        Some(Problem::BadCharacters)
    } else {
        None
    }
}

/// Dante's own device name rule (dstack `valid_device_name`).
fn dante_name_problem(name: &str) -> Option<Problem> {
    if name.is_empty() {
        Some(Problem::Empty)
    } else if name.len() > MAX_DANTE_NAME_LEN {
        Some(Problem::TooLong)
    } else if name.starts_with('-')
        || name.ends_with('-')
        || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        Some(Problem::BadCharacters)
    } else {
        None
    }
}

/// A unicast-looking dotted IPv4 address (never `0.0.0.0`).
fn dante_ip_problem(ip: &str) -> Option<Problem> {
    match ip.parse::<std::net::Ipv4Addr>() {
        Ok(addr) if !addr.is_unspecified() => None,
        _ => Some(Problem::BadAddress),
    }
}

fn channels_problem(channels: [u32; 2]) -> Option<Problem> {
    if channels.iter().any(|&c| c > MAX_ASIO_CHANNEL) {
        Some(Problem::OutOfRange)
    } else if channels[0] == channels[1] {
        Some(Problem::SameChannel)
    } else {
        None
    }
}

fn stream_problem(name: &str) -> Option<Problem> {
    if name.is_empty() {
        Some(Problem::Empty)
    } else if name.len() > MAX_STREAM_NAME_LEN {
        Some(Problem::TooLong)
    } else if !name.bytes().all(|b| (0x20..=0x7e).contains(&b)) {
        Some(Problem::BadCharacters)
    } else {
        None
    }
}

/// The first problem of entry `index` on its own (the list rules — counts,
/// duplicate ids — are [`validate_list`]'s).
pub fn validate_entry(index: usize, e: &OutputEntry) -> Result<(), EntryError> {
    let err = |field: &'static str, problem: Problem| EntryError {
        index,
        id: e.id.clone(),
        field,
        problem,
    };
    if let Some(p) = id_problem(&e.id) {
        return Err(err("id", p));
    }
    if let Some(p) = name_problem(&e.name) {
        return Err(err("name", p));
    }
    if let RateChoice::Fixed(hz) = e.rate
        && !SUPPORTED_RATES.contains(&hz)
    {
        return Err(err("rate", Problem::UnsupportedRate));
    }
    if !audio_delay::in_range(e.delay_ms) {
        return Err(err("delay_ms", Problem::DelayOutOfRange));
    }
    if !crate::output_gain::in_range(e.gain_db) {
        return Err(err("gain_db", Problem::GainOutOfRange));
    }
    match e.kind {
        OutputType::Vban => {
            let Some(v) = &e.vban else {
                return Err(err("vban", Problem::Missing));
            };
            if let Some(p) = host_problem(&v.host) {
                return Err(err("vban.host", p));
            }
            if v.port == 0 {
                return Err(err("vban.port", Problem::BadPort));
            }
            if let Some(p) = stream_problem(&v.stream_name) {
                return Err(err("vban.stream_name", p));
            }
        }
        OutputType::Asio => {
            let Some(a) = &e.asio else {
                return Err(err("asio", Problem::Missing));
            };
            if let Some(p) = driver_problem(&a.driver) {
                return Err(err("asio.driver", p));
            }
            if let Some(p) = channels_problem(a.channels) {
                return Err(err("asio.channels", p));
            }
        }
        OutputType::Dante => {
            let Some(d) = &e.dante else {
                return Err(err("dante", Problem::Missing));
            };
            if let Some(p) = dante_name_problem(&d.device) {
                return Err(err("dante.device", p));
            }
            let nic = d.nic();
            if let Some(p) = nic.and_then(|n| label_problem(n, MAX_NIC_NAME_LEN)) {
                return Err(err("dante.nic", p));
            }
            // #382: an adapter's name is enough; an address beside it must
            // still be one.
            let ip_optional = nic.is_some() && d.ip.is_empty();
            if let Some(p) = dante_ip_problem(&d.ip).filter(|_| !ip_optional) {
                return Err(err("dante.ip", p));
            }
            if d.latency_ms
                .is_some_and(|ms| !audio_delay::dante_latency_in_range(ms))
            {
                return Err(err("dante.latency_ms", Problem::DanteLatencyOutOfRange));
            }
        }
    }
    Ok(())
}

/// The driver of an ASIO entry (`None` for any other type).
pub fn asio_driver(e: &OutputEntry) -> Option<&str> {
    match e.kind {
        OutputType::Asio => e.asio.as_ref().map(|a| a.driver.as_str()),
        OutputType::Vban | OutputType::Dante => None,
    }
}

/// `e` names the driver of an ASIO entry in `earlier` (a driver takes one
/// client; a switched-off entry still names its driver).
pub fn driver_taken(earlier: &[OutputEntry], e: &OutputEntry) -> bool {
    asio_driver(e).is_some_and(|d| earlier.iter().any(|p| asio_driver(p) == Some(d)))
}

/// The destination of a VBAN entry (`None` for any other type).
fn vban_dest(e: &OutputEntry) -> Option<&VbanDest> {
    match e.kind {
        OutputType::Vban => e.vban.as_ref(),
        OutputType::Asio | OutputType::Dante => None,
    }
}

/// Two VBAN destinations are one receiver's one stream: the same port, the
/// same host and the same stream name, ASCII case ignored in both (a host
/// name is case-blind, and so is a VBAN receiver's stream name).
fn same_destination(a: &VbanDest, b: &VbanDest) -> bool {
    a.port == b.port
        && a.host.eq_ignore_ascii_case(&b.host)
        && a.stream_name.eq_ignore_ascii_case(&b.stream_name)
}

/// #233 release review: `e` sends to the destination of a VBAN entry in
/// `earlier` (a switched-off entry still names its destination, like an
/// ASIO driver): two senders of one stream to one receiver.
pub fn destination_taken(earlier: &[OutputEntry], e: &OutputEntry) -> bool {
    vban_dest(e).is_some_and(|d| {
        earlier
            .iter()
            .any(|p| vban_dest(p).is_some_and(|q| same_destination(d, q)))
    })
}

/// How many entries of a type the list may hold.
pub fn max_of_type(kind: OutputType) -> usize {
    match kind {
        OutputType::Vban => MAX_VBAN_OUTPUTS,
        OutputType::Asio => MAX_ASIO_OUTPUTS,
        OutputType::Dante => MAX_DANTE_OUTPUTS,
    }
}

/// The whole list: at most [`MAX_OUTPUTS`] entries, [`MAX_VBAN_OUTPUTS`]
/// VBAN and [`MAX_ASIO_OUTPUTS`] ASIO ones, every entry valid, ids unique,
/// each ASIO driver named once ([`driver_taken`]) and each VBAN destination
/// once ([`destination_taken`]: the dashboard and a PATCH; the stored read
/// does not skip it, so a list stored before keeps running as it was).
pub fn validate_list(entries: &[OutputEntry]) -> Result<(), ListError> {
    if entries.len() > MAX_OUTPUTS {
        return Err(ListError::TooMany {
            count: entries.len(),
        });
    }
    for kind in [OutputType::Vban, OutputType::Asio, OutputType::Dante] {
        let count = entries.iter().filter(|e| e.kind == kind).count();
        let max = max_of_type(kind);
        if count > max {
            return Err(ListError::TooManyOfType { kind, count, max });
        }
    }
    for (i, e) in entries.iter().enumerate() {
        validate_entry(i, e).map_err(ListError::Entry)?;
        let earlier = &entries[..i];
        let problem = if earlier.iter().any(|p| p.id == e.id) {
            Some(("id", Problem::Duplicate))
        } else if driver_taken(earlier, e) {
            Some(("asio.driver", Problem::DriverTaken))
        } else if destination_taken(earlier, e) {
            Some(("vban", Problem::DestinationTaken))
        } else {
            None
        };
        if let Some((field, problem)) = problem {
            return Err(ListError::Entry(EntryError {
                index: i,
                id: e.id.clone(),
                field,
                problem,
            }));
        }
    }
    Ok(())
}

/// The rate an output with `rate` runs at on a network at `network` Hz.
pub fn effective_rate(rate: RateChoice, network: u32) -> u32 {
    match rate {
        RateChoice::Network => network,
        RateChoice::Fixed(hz) => hz,
    }
}

fn id_number(id: &str) -> Option<u64> {
    id.strip_prefix("out-")?.parse().ok()
}

/// The next free `out-N`: one above the highest N in use (a hand-edited id
/// at the top of the range saturates; validation then names the duplicate).
pub fn next_id(entries: &[OutputEntry]) -> String {
    let max = entries
        .iter()
        .filter_map(|e| id_number(&e.id))
        .max()
        .unwrap_or(0);
    format!("out-{}", max.saturating_add(1))
}

/// The entry the dashboard's "add VBAN" creates: its host is left for the
/// operator (validation refuses it empty).
pub fn new_vban(entries: &[OutputEntry]) -> OutputEntry {
    let id = next_id(entries);
    let n = id_number(&id).unwrap_or(1);
    let entry = OutputEntry::vban(
        &id,
        &format!("VBAN {n}"),
        VbanDest {
            host: String::new(),
            port: DEFAULT_VBAN_PORT,
            stream_name: default_stream_name(),
            format: VbanSampleFormat::Int24,
        },
    );
    at_default_delay(entry)
}

/// A new entry as the dashboard adds it.
fn at_default_delay(entry: OutputEntry) -> OutputEntry {
    OutputEntry {
        delay_ms: DEFAULT_DELAY_MS,
        ..entry
    }
}

/// The entry the dashboard's "add ASIO" creates: the driver it is given
/// (the first one the box lists, or none, which validation refuses) on
/// channels 1 and 2.
pub fn new_asio(entries: &[OutputEntry], driver: &str) -> OutputEntry {
    let id = next_id(entries);
    let n = id_number(&id).unwrap_or(1);
    let entry = OutputEntry::asio(
        &id,
        &format!("ASIO {n}"),
        AsioDest {
            driver: driver.to_string(),
            channels: [0, 1],
            loop_check: false,
        },
    );
    at_default_delay(entry)
}

/// The entry the dashboard's "add Dante" creates: switched off (#285: the
/// production gate), its address left for the operator (validation refuses
/// it empty).
pub fn new_dante(entries: &[OutputEntry]) -> OutputEntry {
    let id = next_id(entries);
    let mut entry = OutputEntry::dante(
        &id,
        "Dante",
        DanteDest {
            device: "SongPlayer".to_string(),
            ip: String::new(),
            nic: None,
            latency_ms: None,
        },
    );
    entry.enabled = false;
    at_default_delay(entry)
}

/// The stored (0-based) ASIO channel of the dashboard's 1-based `shown`
/// one. A shown 0 is no channel: it wraps to `u32::MAX`, which validation
/// refuses ("musí byť 1 až 512"), and [`asio_channel_shown`] shows it as 0
/// again (#233 review round 1: it read as channel 1 without a word).
pub fn asio_channel_index(shown: u32) -> u32 {
    shown.wrapping_sub(1)
}

/// The dashboard's 1-based form of a stored ASIO channel (the inverse of
/// [`asio_channel_index`] for every `u32`).
pub fn asio_channel_shown(index: u32) -> u32 {
    index.wrapping_add(1)
}

/// The dashboard's line for an ASIO output that is not running (`state` is
/// its Slovak state): the reason in Slovak, then the next try — none for a
/// parked driver, which no try can open (only a restart helps; #233 review
/// round 4).
pub fn asio_waiting_text(
    state: &str,
    reason_code: Option<&str>,
    retry_in_s: Option<f64>,
) -> String {
    let mut parts = vec![state.to_string()];
    if let Some(code) = reason_code {
        parts.push(asio_reason_sk(code).to_string());
    }
    if let Some(s) = retry_in_s
        && reason_code != Some("parked")
    {
        parts.push(format!("ďalší pokus o {s:.0} s"));
    }
    parts.join(" · ")
}

/// Why the dashboard's "Pridať výstup ASIO" is off, or `None` when an ASIO
/// output can be added: the driver list is still loading (an empty text),
/// its read failed, or the box lists no driver (#233 review round 2: a row
/// with no driver to pick would only be refused).
pub fn asio_add_refusal(listed: Option<&[String]>, read_failed: bool) -> Option<&'static str> {
    match listed {
        Some([]) => Some("V systéme nie je žiadny ovládač ASIO"),
        Some(_) => None,
        None if read_failed => Some("Zoznam ovládačov ASIO sa nenačítal"),
        None => Some(""),
    }
}

/// The dashboard's driver choices for an ASIO entry, `(value, label)`: the
/// box's listed drivers, then the entry's own driver when the list lacks
/// it. That driver is marked "(nenájdený)" only when the list is KNOWN
/// (`Some`); while it is unknown (not read yet, or its read failed) it is
/// offered unmarked — the dashboard claims only what it was told (#225,
/// #233 review round 1). An entry with no driver adds nothing.
pub fn asio_driver_options(listed: Option<&[String]>, current: &str) -> Vec<(String, String)> {
    let mut options: Vec<(String, String)> = listed
        .unwrap_or_default()
        .iter()
        .map(|n| (n.clone(), n.clone()))
        .collect();
    if !current.is_empty() && !options.iter().any(|(value, _)| value == current) {
        let label = match listed {
            Some(_) => format!("{current} (nenájdený)"),
            None => current.to_string(),
        };
        options.push((current.to_string(), label));
    }
    options
}

/// The Slovak reason of a waiting ASIO output, by the server's stable code
/// (`sp-server` `asio_state::Reason::code`; its English text is the
/// tooltip). An unknown code (a later version's) reads as such.
pub fn asio_reason_sk(code: &str) -> &'static str {
    match code {
        "not_found" => "ovládač nie je v systéme",
        "busy" => "ovládač používa iný program",
        "refused" => "ovládač sa nedá použiť",
        "failed" => "chyba ovládača",
        "reset" => "ovládač sa reštartuje",
        "rate_changed" => "ovládač zmenil frekvenciu",
        "clock_lost" => "ovládač stratil hodinový signál",
        "stalled" => "ovládač neodpovedá",
        "windows_only" => "ASIO funguje len vo Windows",
        "held" => "predchádzajúci výstup ešte neuvoľnil ovládač",
        "parked" => "ovládač zamrzol — pomôže len reštart MediaPlayera",
        "no_clock" => "ovládač nedáva hodiny — napr. DVS nebeží alebo chýbajú hodiny Dante PTP",
        "clock_off_rate" => {
            "karta neberie zvuk svojou frekvenciou — hodiny sa nedajú použiť (napr. SoundGrid bez siete)"
        }
        "host_down" => "zvukový proces ASIO (sp-audio-host) nebeží — MediaPlayer ho spúšťa znova",
        _ => "neznámy dôvod",
    }
}

/// The stream name as #210 put it on the wire (`vban_packet::stream_name_bytes`):
/// its first 16 characters, each non-ASCII or control character as `_`.
pub fn wire_stream_name(name: &str) -> String {
    name.chars()
        .take(MAX_STREAM_NAME_LEN)
        .map(|c| {
            if c.is_ascii() && !c.is_ascii_control() {
                c
            } else {
                '_'
            }
        })
        .collect()
}

#[cfg(test)]
#[path = "audio_outputs_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "audio_outputs_tests_dante.rs"]
mod tests_dante;

#[cfg(test)]
#[path = "audio_outputs_tests_gain.rs"]
mod tests_gain;
