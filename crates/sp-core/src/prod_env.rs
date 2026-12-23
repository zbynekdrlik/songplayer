//! #233 (PP's SoundGrid pops, 11.10.2026): the production environment's
//! vocabulary — what can be wrong with a box ([`EnvProblem`]), its stable
//! code and its Slovak text, the status `GET /api/v1/status.environment` and
//! `GET /api/v1/environment` carry ([`EnvironmentStatus`]), and the health
//! bar's segment ([`label`]).
//!
//! The owner's rule: a production PC runs Windows LTSC or Windows IoT
//! Enterprise (his ruling of 11.10.2026), with Windows Defender's real-time
//! protection OFF. Nothing may scan what SongPlayer launches: on PP every
//! Defender scan of a launched yt-dlp made
//! the Waves SoundGrid driver resync (A/B/A, kernel trace). sp-server's
//! `prod_env` reads the facts and decides; this module only names the outcome
//! (WASM-safe: the dashboard shows it). The firewall: every profile off (a
//! PC with no Dante leg only, #340), or dstack's standard ([`firewall`],
//! #255, the owner's ruling on dstack#155, 10.11.2026).
//!
//! #255 adds the production PC's audio profile ([`audio`]): the network
//! adapter the SoundGrid driver uses (its chosen port) runs an NDIS driver
//! with Waves' settings, automatic updates are off and Windows Update
//! installs no driver, MMCSS is set for Pro Audio; the rest is reported only
//! ([`notes_label`]).

use serde::{Deserialize, Serialize};

use crate::health::HealthTone;

#[path = "prod_env_audio.rs"]
pub mod audio;

#[path = "prod_env_firewall.rs"]
pub mod firewall;

#[path = "prod_env_network.rs"]
pub mod network;

use audio::{AudioProfile, MmcssSetting, NicSetting};
use firewall::{DANTE_LEG_GROUP, FirewallDefaults, FirewallMode};
use network::{NetProblem, TwoNetworksView};

/// A Windows Firewall profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FirewallProfile {
    Domain,
    Private,
    Public,
}

impl FirewallProfile {
    /// Every profile, in the order the status lists them.
    pub const ALL: [FirewallProfile; 3] = [Self::Domain, Self::Private, Self::Public];

    /// The profile's name in a problem code (`firewall_on:<name>`).
    pub fn name(self) -> &'static str {
        match self {
            Self::Domain => "domain",
            Self::Private => "private",
            Self::Public => "public",
        }
    }

    /// The profile's name in a Slovak problem text.
    pub fn name_sk(self) -> &'static str {
        match self {
            Self::Domain => "doménový",
            Self::Private => "súkromný",
            Self::Public => "verejný",
        }
    }
}

/// A fact the check could not read: never taken as fine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unreadable {
    Edition,
    /// The build number, needed for an IoT Enterprise edition (Windows 11
    /// only).
    Build,
    Defender,
    /// The antivirus products the Security Center lists.
    Antivirus,
    Firewall(FirewallProfile),
    /// #255 (dstack#155): a profile that is on has no default actions in
    /// the active store.
    FirewallDefaults(FirewallProfile),
    /// #255 (dstack#155): the enabled Block rules could not be listed.
    FirewallRules,
    /// #255: SoundGrid (the service, its driver's chosen port, the
    /// interfaces).
    SoundGrid,
    /// #255: Windows Update's policies (automatic updates, the driver
    /// exclusion) and (#333) the Microsoft Store's automatic app updates.
    WindowsUpdate,
    /// #255: MMCSS's system profile.
    Mmcss,
    /// #285: the wired adapters could not be listed.
    WiredNics,
}

/// One way a box is not a production environment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EnvProblem {
    /// The Windows edition (its `EditionID`, and the build when it was read)
    /// is neither an LTSC edition nor Windows 11 IoT Enterprise.
    EditionNotAllowed { edition: String, build: Option<u32> },
    /// Windows Defender's real-time protection is on.
    DefenderRealtimeOn,
    /// Another of Defender's protections is on, as Defender's own status
    /// reports it (#255): `behavior_monitoring`, `ioav`, `on_access`. A
    /// security-intelligence update turned them back on while real-time
    /// stayed off (resolume-snv, 7.11.2026).
    DefenderProtectionOn(String),
    /// Windows Defender runs in a mode that still scans files while another
    /// product leads (`AMRunningMode`: passive, EDR block, side-by-side
    /// passive).
    DefenderPassive(String),
    /// Another antivirus product is on (its name, as the Security Center
    /// lists it).
    AntivirusOn(String),
    /// A firewall profile is on, and nothing on the box follows dstack's
    /// standard (no rule of the group, no default Allow): neither of the
    /// two accepted states (#255, dstack#155).
    FirewallOn(FirewallProfile),
    /// #255: dstack's standard is set up, but this profile is off (it wants
    /// every profile on).
    FirewallOff(FirewallProfile),
    /// #255: dstack's standard is set up, but this profile's default
    /// actions are not both Allow.
    FirewallDefaultBlock {
        profile: FirewallProfile,
        defaults: FirewallDefaults,
    },
    /// #255: enabled Block rules outside dstack's groups (their names; a
    /// leftover rule of the old group `dstack155` is one, #322).
    FirewallBlockOutsideGroup(Vec<String>),
    /// #255, #401: the group's enabled Block rules are, by name, no set of
    /// `firewall::DANTE_LEG_RULE_SETS`: the names missing from the closest
    /// set and the rules it does not hold (a second rule of one name too).
    FirewallGroupIncomplete {
        missing: Vec<String>,
        unexpected: Vec<String>,
    },
    /// #409: one of dstack's side groups (`firewall::SIDE_GROUPS`) holds an
    /// enabled Block rule, but not exactly its rules: the group, the names
    /// missing and the rules it should not hold.
    FirewallSideGroupIncomplete {
        group: String,
        missing: Vec<String>,
        unexpected: Vec<String>,
    },
    /// #340: every profile is off on a PC that has a Dante leg: the group's
    /// rules filter nothing, the leg is unfiltered.
    FirewallOffWithDanteLeg,
    /// #255: SoundGrid is installed and its driver has no port chosen (no
    /// preferences, no or an empty `LocalLanPort`).
    SoundGridPortUnset,
    /// #255: no adapter has the MAC of the port the SoundGrid driver chose
    /// (12 hex digits).
    SoundGridPortMissing { mac: String },
    /// #255: the adapter the SoundGrid driver uses runs a NetAdapterCx
    /// driver (named by [`audio::nic_label`]).
    SoundGridNicNetAdapterCx { nic: String },
    /// #255: a SoundGrid adapter's setting is not off: its value as read,
    /// or `None` when a setting every adapter must have is missing.
    SoundGridNicSetting {
        nic: String,
        setting: NicSetting,
        value: Option<String>,
    },
    /// #255: a SoundGrid adapter's driver or a setting could not be read.
    SoundGridNicUnreadable { nic: String },
    /// #285: a wired adapter's value is not the production one: as read, or
    /// `None` when a value it must have is not there (the deploy's
    /// `scripts/setup-prod-pc.ps1` writes it; a driver's INF deletes it).
    WiredNicValue {
        nic: String,
        keyword: String,
        value: Option<String>,
    },
    /// #285: a wired adapter's values could not be read.
    WiredNicUnreadable { nic: String },
    /// #337 / #346: a Realtek adapter that carries a Dante leg runs a driver
    /// dstack's NIC standard does not allow (another file, under its
    /// minimum, one it names bad), or one that does not offer a setting the
    /// standard sets (Microsoft's inbox 11.4.211.2022 on an RTL8156: a
    /// 3 / 18 queue, thousands of late Dante packets a minute). `wanted`
    /// names the standard's driver. No deploy repairs it: the driver is
    /// installed by hand.
    DanteNicDriverOld { nic: String, wanted: String },
    /// #346: on a Dante leg, the standard's driver does not offer a keyword
    /// the standard sets (no `Ndi\Params` entry): no deploy can write it.
    WiredNicNotOffered { nic: String, keyword: String },
    /// #346: a Realtek adapter that carries a Dante leg is a chip dstack's
    /// NIC standard has no entry for: it fails until dstack measures it and
    /// adds one (the standard's scope).
    DanteNicNoStandard { nic: String },
    /// #255: Windows Update's automatic updates are not off
    /// (`NoAutoUpdate` is not 1).
    AutoUpdateOn,
    /// #255 lane 2: Windows Update may install drivers
    /// (`ExcludeWUDriversInQualityUpdate` is not 1): a driver push would
    /// undo PP's NDIS driver swap. `scripts/setup-prod-pc.ps1` sets it at
    /// every deploy.
    DriversNotExcluded,
    /// #333: the Microsoft Store may update apps by itself
    /// (`HKLM\SOFTWARE\Policies\Microsoft\WindowsStore` `AutoDownload` is
    /// not 2): dsync measured a Store update (Microsoft.WindowsAppRuntime.2,
    /// 18.11.2026) as a 72–84 µs clock disturbance on PP, and `NoAutoUpdate`
    /// does not cover the Store. `scripts/setup-prod-pc.ps1` sets it at every
    /// deploy.
    StoreAutoUpdatesOn,
    /// #255: an MMCSS value is not the production one: its value as read,
    /// or `None` when it is missing.
    Mmcss {
        setting: MmcssSetting,
        value: Option<String>,
    },
    /// #255 item D: a PC with a Dante leg does not follow dstack's
    /// two-network standard §6 items 1–3 ([`network`]).
    Network(NetProblem),
    /// A fact could not be read, so the box cannot be verified.
    Unreadable(Unreadable),
}

impl EnvProblem {
    /// The problem's stable code: `edition_not_allowed`,
    /// `defender_realtime_on`, `firewall_on:<profile>`, `unreadable:edition`,
    /// `unreadable:defender`, `unreadable:firewall:<profile>`.
    pub fn code(&self) -> String {
        match self {
            Self::EditionNotAllowed { .. } => "edition_not_allowed".to_string(),
            Self::DefenderRealtimeOn => "defender_realtime_on".to_string(),
            Self::DefenderProtectionOn(name) => format!("defender_protection_on:{name}"),
            Self::DefenderPassive(_) => "defender_passive_mode".to_string(),
            Self::AntivirusOn(_) => "antivirus_on".to_string(),
            Self::FirewallOn(p) => format!("firewall_on:{}", p.name()),
            Self::FirewallOff(p) => format!("firewall_off:{}", p.name()),
            Self::FirewallDefaultBlock { profile, .. } => {
                format!("firewall_default_block:{}", profile.name())
            }
            Self::FirewallBlockOutsideGroup(_) => "firewall_block_outside_group".to_string(),
            Self::FirewallGroupIncomplete { .. } => "firewall_group_incomplete".to_string(),
            Self::FirewallSideGroupIncomplete { .. } => {
                "firewall_side_group_incomplete".to_string()
            }
            Self::FirewallOffWithDanteLeg => "firewall_off_with_dante_leg".to_string(),
            Self::SoundGridPortUnset => "soundgrid_port_unset".to_string(),
            Self::SoundGridPortMissing { .. } => "soundgrid_port_missing".to_string(),
            Self::SoundGridNicNetAdapterCx { .. } => "soundgrid_nic_netadaptercx".to_string(),
            Self::SoundGridNicSetting { setting, .. } => {
                format!("soundgrid_nic_setting:{}", setting.name())
            }
            Self::SoundGridNicUnreadable { .. } => "unreadable:soundgrid_nic".to_string(),
            Self::WiredNicValue { keyword, .. } => format!("wired_nic_value:{keyword}"),
            Self::WiredNicUnreadable { .. } => "unreadable:wired_nic".to_string(),
            Self::DanteNicDriverOld { .. } => "dante_nic_driver_old".to_string(),
            Self::DanteNicNoStandard { .. } => "dante_nic_no_standard".to_string(),
            Self::WiredNicNotOffered { keyword, .. } => format!("wired_nic_not_offered:{keyword}"),
            Self::AutoUpdateOn => "windows_auto_update_on".to_string(),
            Self::DriversNotExcluded => "windows_update_drivers_on".to_string(),
            Self::StoreAutoUpdatesOn => "store_auto_updates_on".to_string(),
            Self::Mmcss { setting, .. } => format!("mmcss:{}", setting.name()),
            Self::Network(p) => p.code(),
            Self::Unreadable(Unreadable::Edition) => "unreadable:edition".to_string(),
            Self::Unreadable(Unreadable::Build) => "unreadable:build".to_string(),
            Self::Unreadable(Unreadable::Defender) => "unreadable:defender".to_string(),
            Self::Unreadable(Unreadable::Antivirus) => "unreadable:antivirus".to_string(),
            Self::Unreadable(Unreadable::Firewall(p)) => {
                format!("unreadable:firewall:{}", p.name())
            }
            Self::Unreadable(Unreadable::FirewallDefaults(p)) => {
                format!("unreadable:firewall_defaults:{}", p.name())
            }
            Self::Unreadable(Unreadable::FirewallRules) => "unreadable:firewall_rules".to_string(),
            Self::Unreadable(Unreadable::SoundGrid) => "unreadable:soundgrid".to_string(),
            Self::Unreadable(Unreadable::WindowsUpdate) => "unreadable:windows_update".to_string(),
            Self::Unreadable(Unreadable::Mmcss) => "unreadable:mmcss".to_string(),
            Self::Unreadable(Unreadable::WiredNics) => "unreadable:wired_nics".to_string(),
        }
    }

    /// The problem in Slovak, for the dashboard.
    pub fn text_sk(&self) -> String {
        match self {
            Self::EditionNotAllowed { edition, build } => {
                let build = build.map(|b| format!(" (zostava {b})")).unwrap_or_default();
                format!(
                    "edícia Windows „{edition}“{build} nie je povolená (povolené sú len \
                     Windows LTSC a Windows 11 IoT Enterprise)"
                )
            }
            Self::DefenderRealtimeOn => {
                "ochrana Windows Defender v reálnom čase je zapnutá".to_string()
            }
            Self::DefenderProtectionOn(name) => {
                let what = match name.as_str() {
                    "behavior_monitoring" => "sledovanie správania",
                    "ioav" => "kontrola stiahnutých súborov (IOAV)",
                    "on_access" => "kontrola súborov pri prístupe",
                    other => other,
                };
                format!("ochrana Windows Defender „{what}“ je zapnutá")
            }
            Self::DefenderPassive(mode) => {
                format!("Windows Defender beží v režime „{mode}“ a súbory stále kontroluje")
            }
            Self::AntivirusOn(name) => format!("antivírus „{name}“ je zapnutý"),
            Self::FirewallOn(p) => format!(
                "brána firewall je zapnutá ({} profil) a nie je nastavená podľa štandardu dstack \
                 (skupina pravidiel „{DANTE_LEG_GROUP}“)",
                p.name_sk()
            ),
            Self::FirewallOff(p) => format!(
                "brána firewall je vypnutá ({} profil), hoci štandard dstack je nastavený — \
                 má byť zapnutá vo všetkých profiloch",
                p.name_sk()
            ),
            Self::FirewallDefaultBlock { profile, defaults } => format!(
                "brána firewall ({} profil): predvolená akcia má byť povoliť (prichádzajúce: {}, \
                 odchádzajúce: {})",
                profile.name_sk(),
                firewall::action_sk(defaults.inbound),
                firewall::action_sk(defaults.outbound)
            ),
            Self::FirewallBlockOutsideGroup(names) => format!(
                "brána firewall má zapnuté blokovacie pravidlá mimo skupiny dstack \
                 („{DANTE_LEG_GROUP}“): {}",
                firewall::names_sk(names)
            ),
            Self::FirewallGroupIncomplete {
                missing,
                unexpected,
            } => format!(
                "skupina pravidiel „{DANTE_LEG_GROUP}“ nemá pravidlá, aké vytvára skript \
                 dstack dante-leg.ps1{}",
                firewall::differences_sk(missing, unexpected)
            ),
            Self::FirewallSideGroupIncomplete {
                group,
                missing,
                unexpected,
            } => format!(
                "skupina pravidiel „{group}“ nemá presne pravidlá, aké určil dstack (žiadne \
                 alebo všetky){}",
                firewall::differences_sk(missing, unexpected)
            ),
            Self::FirewallOffWithDanteLeg => format!(
                "brána firewall je vypnutá a sieť Dante nie je filtrovaná — zapni ju podľa \
                 štandardu dstack: všetky profily zapnuté, predvolená akcia povoliť \
                 (prichádzajúce aj odchádzajúce), skupina pravidiel „{DANTE_LEG_GROUP}“"
            ),
            Self::SoundGridPortUnset => {
                "SoundGrid nemá zvolený sieťový port — nastav ho v SoundGrid \
                 Studio / ovládači"
                    .to_string()
            }
            Self::SoundGridPortMissing { mac } => format!(
                "sieťová karta s MAC {}, ktorú má ovládač SoundGrid zvolenú ako port, sa nenašla",
                audio::mac_colons(mac)
            ),
            Self::SoundGridNicNetAdapterCx { nic } => format!(
                "sieťová karta SoundGrid „{nic}“ beží na ovládači NetAdapterCx (musí bežať na \
                 ovládači NDIS)"
            ),
            Self::SoundGridNicSetting {
                nic,
                setting,
                value: Some(value),
            } => format!(
                "sieťová karta SoundGrid „{nic}“: nastavenie „{}“ nie je vypnuté (hodnota {value})",
                setting.name_sk()
            ),
            Self::SoundGridNicSetting {
                nic,
                setting,
                value: None,
            } => format!(
                "sieťová karta SoundGrid „{nic}“: nastavenie „{}“ chýba",
                setting.name_sk()
            ),
            Self::SoundGridNicUnreadable { nic } => format!(
                "ovládač alebo nastavenia sieťovej karty SoundGrid „{nic}“ sa nepodarilo zistiť"
            ),
            Self::WiredNicValue {
                nic,
                keyword,
                value: Some(value),
            } => format!(
                "sieťová karta „{nic}“: nastavenie „{keyword}“ nie je produkčné (je {value})"
            ),
            Self::WiredNicValue {
                nic,
                keyword,
                value: None,
            } => format!(
                "sieťová karta „{nic}“: hodnota „{keyword}“ v registri chýba (ovládač ju mohol \
                 pri inštalácii zmazať, najbližší deploy ju zapíše)"
            ),
            Self::WiredNicUnreadable { nic } => {
                format!("nastavenia sieťovej karty „{nic}“ sa nepodarilo zistiť")
            }
            Self::DanteNicDriverOld { nic, wanted } => format!(
                "sieťová karta „{nic}“ nesie Dante a jej ovládač nie je podľa štandardu \
                 sieťových kariet (dstack) — nainštaluj {wanted}"
            ),
            Self::WiredNicNotOffered { nic, keyword } => format!(
                "sieťová karta „{nic}“ nesie Dante a jej ovládač neponúka nastavenie „{keyword}“, \
                 ktoré štandard sieťových kariet (dstack) vyžaduje"
            ),
            Self::DanteNicNoStandard { nic } => format!(
                "sieťová karta „{nic}“ nesie Dante a štandard sieťových kariet (dstack) tento \
                 čip Realtek nepozná — pre Dante ju nepoužívaj, kým ho dstack nezmeria a nepridá"
            ),
            Self::AutoUpdateOn => {
                "automatické aktualizácie Windows nie sú vypnuté (NoAutoUpdate)".to_string()
            }
            Self::DriversNotExcluded => {
                "Windows Update nemá vylúčené ovládače (ExcludeWUDriversInQualityUpdate) — \
                 aktualizácia môže vymeniť ovládač sieťovej karty"
                    .to_string()
            }
            Self::StoreAutoUpdatesOn => {
                "automatické aktualizácie aplikácií z Microsoft Store nie sú vypnuté \
                 (AutoDownload) — aktualizácia rozruší hodiny počítača"
                    .to_string()
            }
            Self::Mmcss {
                setting,
                value: Some(value),
            } => format!(
                "MMCSS: {} je {value} (má byť {})",
                setting.label(),
                setting.wanted()
            ),
            Self::Mmcss {
                setting,
                value: None,
            } => format!(
                "MMCSS: {} chýba (má byť {})",
                setting.label(),
                setting.wanted()
            ),
            Self::Network(p) => p.text_sk(),
            Self::Unreadable(Unreadable::Edition) => {
                "edíciu Windows sa nepodarilo zistiť".to_string()
            }
            Self::Unreadable(Unreadable::Build) => {
                "zostavu Windows sa nepodarilo zistiť".to_string()
            }
            Self::Unreadable(Unreadable::Defender) => {
                "stav ochrany Windows Defender v reálnom čase sa nepodarilo zistiť".to_string()
            }
            Self::Unreadable(Unreadable::Antivirus) => {
                "zoznam antivírusových programov sa nepodarilo zistiť".to_string()
            }
            Self::Unreadable(Unreadable::Firewall(p)) => format!(
                "stav brány firewall ({} profil) sa nepodarilo zistiť",
                p.name_sk()
            ),
            Self::Unreadable(Unreadable::FirewallDefaults(p)) => format!(
                "predvolené akcie brány firewall ({} profil) sa nepodarilo zistiť",
                p.name_sk()
            ),
            Self::Unreadable(Unreadable::FirewallRules) => {
                "blokovacie pravidlá brány firewall sa nepodarilo zistiť".to_string()
            }
            Self::Unreadable(Unreadable::SoundGrid) => {
                "väzby protokolu SoundGrid na sieťové karty sa nepodarilo zistiť".to_string()
            }
            Self::Unreadable(Unreadable::WindowsUpdate) => {
                "nastavenia aktualizácií (Windows Update, Microsoft Store) sa nepodarilo zistiť"
                    .to_string()
            }
            Self::Unreadable(Unreadable::Mmcss) => {
                "nastavenia MMCSS sa nepodarilo zistiť".to_string()
            }
            Self::Unreadable(Unreadable::WiredNics) => {
                "zoznam sieťových kariet sa nepodarilo zistiť".to_string()
            }
        }
    }

    /// The problem as the status carries it.
    pub fn view(&self) -> ProblemView {
        ProblemView {
            code: self.code(),
            text_sk: self.text_sk(),
        }
    }
}

/// One problem on the status: its code and its Slovak text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProblemView {
    pub code: String,
    pub text_sk: String,
}

/// Each firewall profile: on, off, or `None` when it could not be read;
/// #255 (dstack#155): which accepted state the firewall is in and the facts
/// dstack's standard is judged by.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FirewallState {
    #[serde(default)]
    pub domain: Option<bool>,
    #[serde(default)]
    pub private: Option<bool>,
    #[serde(default)]
    pub public: Option<bool>,
    /// `off`, `dante_leg` or `other` (`None`: a profile was not read).
    #[serde(default)]
    pub mode: Option<FirewallMode>,
    /// Each profile's default actions (domain, private, public; `None`: not
    /// read).
    #[serde(default)]
    pub defaults: [Option<FirewallDefaults>; 3],
    /// #322: the enabled Block rules of the group `dstack Dante leg`
    /// (`None`: not read, or an older server).
    #[serde(default)]
    pub dante_leg_group_rules: Option<u32>,
    /// The enabled Block rules outside dstack's groups (#409: the second is
    /// `dstack NDI off the Dante leg`), by name (`None`: not read).
    #[serde(default)]
    pub block_rules_outside_group: Option<Vec<String>>,
}

/// The production environment as `GET /api/v1/status.environment` and
/// `GET /api/v1/environment` show it. The default is the state before the
/// first check: not checked, not ok, no problem named.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EnvironmentStatus {
    /// A check has run (false only right after the start).
    #[serde(default)]
    pub checked: bool,
    /// Checked, and no problem. False before the first check.
    #[serde(default)]
    pub ok: bool,
    /// Why nothing is checked here (off Windows), else none.
    #[serde(default)]
    pub note: Option<String>,
    /// The Windows `EditionID` (`IoTEnterpriseS`, `IoTEnterprise`, …).
    #[serde(default)]
    pub edition_id: Option<String>,
    /// The Windows `ProductName`, for the operator.
    #[serde(default)]
    pub product_name: Option<String>,
    /// The Windows build (`CurrentBuildNumber`, 22000 and up = Windows 11).
    #[serde(default)]
    pub build_number: Option<u32>,
    /// The edition is an LTSC edition.
    #[serde(default)]
    pub ltsc: Option<bool>,
    /// The edition is allowed in production (LTSC, or Windows 11 IoT
    /// Enterprise).
    #[serde(default)]
    pub edition_allowed: Option<bool>,
    /// Windows Defender's real-time protection is on.
    #[serde(default)]
    pub defender_realtime: Option<bool>,
    /// Windows Defender runs in a passive / EDR block mode (still scans).
    #[serde(default)]
    pub defender_passive: Option<bool>,
    /// Defender's other protections that are on (#255: `behavior_monitoring`,
    /// `ioav`, `on_access`; `[]`: none; `None`: not read).
    #[serde(default)]
    pub defender_protections_on: Option<Vec<String>>,
    /// Windows Defender's running mode (`AMRunningMode`), for the operator.
    #[serde(default)]
    pub defender_mode: Option<String>,
    /// Windows Defender's antivirus engine is on (`AntivirusEnabled`), for
    /// the operator.
    #[serde(default)]
    pub defender_antivirus_enabled: Option<bool>,
    /// The other antivirus products that are on (`[]`: none; `None`: not
    /// read).
    #[serde(default)]
    pub antivirus_on: Option<Vec<String>>,
    /// Each firewall profile.
    #[serde(default)]
    pub firewall: FirewallState,
    /// #255: the production PC's audio profile (the SoundGrid adapter,
    /// Windows Update, MMCSS, the wired adapters, power) and its report-only
    /// notes.
    #[serde(default)]
    pub audio: AudioProfile,
    /// #255 item D: the two-network facts (`None`: not checked here, or an
    /// older server).
    #[serde(default)]
    pub two_networks: Option<TwoNetworksView>,
    /// Every problem, in a fixed order: the edition, Defender, the firewall's
    /// domain, private and public profile, then the audio profile's.
    #[serde(default)]
    pub problems: Vec<ProblemView>,
    /// Why a fact could not be read (English, for the log and the box).
    #[serde(default)]
    pub read_errors: Vec<String>,
    /// When the last check ran (UTC unix ms).
    #[serde(default)]
    pub checked_at_ms: Option<i64>,
}

/// The health bar's `data-environment` marker of the last poll: `unchecked`
/// (no check yet, or no answer yet: the default status), `ok` (checked,
/// no problem), `violated` (anything else). A spec asserts it before it
/// asserts the red segment's ABSENCE, so a page whose poll has not landed
/// cannot pass for one that holds (review finding 5).
pub fn marker(status: &EnvironmentStatus) -> &'static str {
    if !status.checked {
        "unchecked"
    } else if status.ok && status.problems.is_empty() {
        "ok"
    } else {
        "violated"
    }
}

/// What the health bar's tooltip says before the problems.
pub const RULE_SK: &str = "Produkčný počítač musí bežať na Windows LTSC alebo Windows 11 IoT \
     Enterprise, s vypnutou ochranou Windows Defender v reálnom čase (ani v pasívnom režime), \
     bez iného antivírusu — nič nesmie kontrolovať programy, ktoré MediaPlayer spúšťa. \
     Brána firewall je vypnutá vo všetkých profiloch (len počítač bez siete Dante), alebo zapnutá vo všetkých \
     podľa štandardu dstack: predvolene všetko povolené a blokujú len skupiny pravidiel dstack \
     („dstack Dante leg“ a „dstack NDI off the Dante leg“). \
     Sieťová karta, ktorú má ovládač SoundGrid zvolenú ako port, beží na ovládači NDIS s vypnutým moderovaním \
     prerušení, riadením toku a úsporou energie, automatické aktualizácie Windows sú vypnuté a MMCSS je nastavené \
     pre Pro Audio. Počítač so sieťou Dante má zapnutú jednu fyzickú sieťovú kartu, jednu predvolenú trasu cez LAN \
     a sieť Dante bez brány, s metrikou 900, bez registrácie v DNS, bez NetBIOS, zdieľania a klienta siete.";

/// The health bar's segment, shown only while a check names a problem:
/// `Prostredie: <the first problem>` (and ` (+N)` for N more), red, with the
/// rule and every problem as the tooltip. Nothing before the first check or
/// while the box holds.
pub fn label(status: &EnvironmentStatus) -> Option<(HealthTone, String, String)> {
    let first = status.problems.first()?;
    let more = status.problems.len() - 1;
    let text = if more == 0 {
        format!("Prostredie: {}", first.text_sk)
    } else {
        format!("Prostredie: {} (+{more})", first.text_sk)
    };
    let found = status
        .problems
        .iter()
        .map(|p| p.text_sk.as_str())
        .collect::<Vec<_>>()
        .join("; ");
    let tip = format!("{RULE_SK} Zistené: {found}.");
    Some((HealthTone::Error, text, tip))
}

/// What the notes segment's tooltip says before the notes.
pub const NOTES_SK: &str = "Len hlásené, nie je to chyba (#255):";

/// #255: the health bar's grey segment for the audio profile's report-only
/// facts that are not the production ones (`status.audio.notes`):
/// `Profil PC: <N> poznámky`, the notes and the power scheme as its tooltip.
/// Nothing while there is none. Never a problem: the box still holds.
pub fn notes_label(status: &EnvironmentStatus) -> Option<(HealthTone, String, String)> {
    let notes = &status.audio.notes;
    if notes.is_empty() {
        return None;
    }
    let n = notes.len();
    let text = format!("Profil PC: {n} {}", notes_word(n));
    let mut tip = format!("{NOTES_SK} {}.", notes.join("; "));
    let power = &status.audio.power;
    if let Some(guid) = &power.scheme_guid {
        let name = power.scheme_name.as_deref().unwrap_or("bez názvu");
        tip.push_str(&format!(" Plán napájania: {name} ({guid})."));
    }
    Some((HealthTone::Off, text, tip))
}

/// "poznámka" in Slovak after a count: 1, 2–4, else.
pub fn notes_word(n: usize) -> &'static str {
    match n {
        1 => "poznámka",
        2..=4 => "poznámky",
        _ => "poznámok",
    }
}

#[cfg(test)]
#[path = "prod_env_tests.rs"]
mod tests;
