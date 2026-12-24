//! #405: the contract's status, judged from what SongPlayer already knows of
//! itself ([`Facts`]). Pure.
//!
//! - `bad`: `SP-program` is not going out: no boundary was served with an
//!   NDI sender attached for [`OUTPUT_STALE_100NS`] (or none yet; an NDI
//!   re-init's gap is shorter);
//! - `warn`: everything else that needs somebody: the source on program
//!   cannot play ([`source_problem`]), nobody receives NDI `SP-program` or it is not listed right, an audio output waits, a stored
//!   output is unreadable, the PC's environment, the GPU's clocks;
//! - `ok`: no problem. An output that only opens is none.

use std::net::Ipv4Addr;

use serde::Serialize;
use sp_core::audio_outputs::asio_reason_sk;
use sp_core::audio_outputs_save::vban_reason_sk;
use sp_core::config::PROGRAM_INPUT_ID;
use sp_core::dante_status::{DanteFigures, dante_reason_sk};
use sp_core::gpu_clocks::{GpuClocksState, GpuClocksStatus};

use crate::dante_guard::Cidr;
use crate::mdns::is_real_lan_ipv4;
use crate::playback::audio_out::{OutputStatus, STATE_RUNNING, STATE_WAITING};
use crate::playback::failure_backoff::FIRST_PAUSED;
use crate::playback::ndi_discover::{NOT_DISCOVERABLE_REASON, ON_DANTE_REASON};
use crate::playback::ndi_health::PipelineHealthSnapshot;
use crate::playback::ndi_health_expect::PROGRAM_NO_RECEIVER_REASON;
use crate::playback::program_bus::PROGRAM_NDI_NAME;

/// The contract's version SongPlayer follows.
pub const CONTRACT: u32 = 2;
/// The service's name on the Map.
pub const APP: &str = "songplayer";
/// How long `SP-program` may put nothing on the wire before it counts as not
/// going out: 5 s (it sends 30 frames a second, its own black included).
pub const OUTPUT_STALE_100NS: i64 = 5 * 10_000_000;

const NO_OUTPUT: &str = "SP-program nejde von: na sieť neodchádza žiadny obraz ani zvuk";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Health {
    Ok,
    Warn,
    Bad,
}

/// The PC the service runs on (contract §2).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Machine {
    pub name: String,
    pub addresses: Vec<Ipv4Addr>,
}

/// One connection the service holds (contract §1.6).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Link {
    pub id: String,
    pub to: String,
    pub kind: &'static str,
    /// `down`: it leaves the service (`up` would come to it).
    pub direction: &'static str,
    pub health: Health,
    pub problems: Vec<String>,
    pub detail: String,
    /// Left out when SongPlayer does not measure it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latency_ms: Option<f64>,
}

/// `GET /api/status`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Status {
    pub app: &'static str,
    pub version: &'static str,
    pub run_id: String,
    pub contract: u32,
    pub health: Health,
    pub problems: Vec<String>,
    /// `null` when nothing names this PC.
    pub machine: Option<Machine>,
    /// SongPlayer is the hall's program source: always `on`, never switched
    /// from here.
    pub state: &'static str,
    pub switchable: bool,
    pub links: Vec<Link>,
}

/// What the status is judged from.
#[derive(Clone, Debug, Default)]
pub struct Facts {
    pub run_id: String,
    pub now_100ns: i64,
    /// `SP-program`'s last boundary served with a sender attached; 0 = none
    /// yet (`ProgramHealth::last_wire_stamp_100ns`).
    pub last_wire_stamp_100ns: i64,
    pub receivers: i32,
    /// Why the source on program cannot play ([`source_problem`]).
    pub source_problem: Option<String>,
    /// `degraded_reason` of `GET /api/v1/program`.
    pub degraded_reason: Option<&'static str>,
    pub outputs: Vec<OutputStatus>,
    /// Stored outputs this version cannot run.
    pub outputs_problems: Vec<String>,
    /// The environment's problems, in Slovak.
    pub environment: Vec<String>,
    pub gpu_clocks: GpuClocksStatus,
    /// Why the thread holding the GPU's clocks is stuck in a driver call.
    pub gpu_hung: Option<String>,
    pub machine_name: Option<String>,
    /// The PC's addresses on the rig's networks ([`rig_addresses`]).
    pub addresses: Vec<Ipv4Addr>,
}

/// This PC's addresses on the rig's networks: those of its interfaces
/// (`(ip, prefix)`) in the subnet of the LAN leg (the interface holding
/// `lan`, the address `/api/v1/status` names `lan_ip`) or in one of the
/// `dante` subnets. A VPN's or a virtual switch's address is on none: two PCs
/// can hold the same one, and dcontroller joins what it reads at an address
/// to the machine. Each once, in order.
pub fn rig_addresses(
    ifaces: &[(Ipv4Addr, u8)],
    lan: Option<Ipv4Addr>,
    dante: &[Cidr],
) -> Vec<Ipv4Addr> {
    let leg = ifaces
        .iter()
        .filter(|(ip, _)| Some(*ip) == lan)
        .filter_map(|&(ip, prefix)| Cidr::new(ip, prefix));
    let nets: Vec<Cidr> = leg.chain(dante.iter().copied()).collect();
    let mut held: Vec<Ipv4Addr> = ifaces
        .iter()
        .map(|&(ip, _)| ip)
        .filter(|ip| is_real_lan_ipv4(*ip) && nets.iter().any(|net| net.contains(*ip)))
        .collect();
    held.sort_unstable();
    held.dedup();
    held
}

/// Why the source on program cannot play: a playlist by its pipeline's
/// health `row` (from the third video in a row that does not open the
/// playlist waits between tries, `failure_backoff.rs`; else its
/// `degraded_reason`), "OBS manuál" while its NDI input is not connected.
pub fn source_problem(
    source: Option<i64>,
    row: Option<&PipelineHealthSnapshot>,
    input_connected: bool,
) -> Option<String> {
    let source = source?;
    if source == PROGRAM_INPUT_ID {
        return (!input_connected)
            .then(|| "Na programe je OBS manuál a jeho NDI vstup nie je pripojený".to_string());
    }
    let row = row.filter(|row| row.playlist_id == source)?;
    if let Some(failed) = row
        .open_failures
        .as_ref()
        .filter(|f| f.count >= FIRST_PAUSED)
    {
        return Some(format!(
            "Playlist na programe ({}) nehrá: neotvorených videí po sebe: {}",
            row.ndi_name, failed.count
        ));
    }
    let reason = row.degraded_reason.as_ref()?;
    Some(format!(
        "Playlist na programe ({}) nedodáva obraz: {reason}",
        row.ndi_name
    ))
}

fn degraded_sk(reason: &'static str) -> &'static str {
    match reason {
        PROGRAM_NO_RECEIVER_REASON => "NDI SP-program nikto neprijíma",
        NOT_DISCOVERABLE_REASON => "NDI SP-program nie je v sieti viditeľné",
        ON_DANTE_REASON => "NDI SP-program sa ohlasuje v sieti Dante",
        other => other,
    }
}

/// Why an output waits, in Slovak where its reason has a code.
fn waiting_reason(o: &OutputStatus) -> String {
    let card = o.asio.as_ref().and_then(|a| a.reason_code);
    match (o.kind, o.reason_code, card) {
        (_, Some(code), _) => vban_reason_sk(code).to_string(),
        ("dante", None, Some(code)) => dante_reason_sk(code).to_string(),
        (_, None, Some(code)) => asio_reason_sk(code).to_string(),
        (_, None, None) => o.reason.clone().unwrap_or_else(|| "čaká".to_string()),
    }
}

/// An enabled output's problem; `None` while it runs under its own name or
/// opens.
fn output_problem(o: &OutputStatus) -> Option<String> {
    let other_name = o.dante.as_ref().and_then(DanteFigures::other_name);
    let why = match (o.state, other_name) {
        _ if !o.enabled => return None,
        (STATE_WAITING, _) => waiting_reason(o),
        (_, Some(name)) => {
            format!("v sieti Dante je ako „{name}“, jeho meno má iné zariadenie")
        }
        (_, None) => return None,
    };
    Some(format!("Zvukový výstup {} ({}): {why}", o.name, o.id))
}

fn gpu_problem(clocks: &GpuClocksStatus, hung: Option<&str>) -> Option<String> {
    if let Some(why) = hung {
        return Some(format!("Grafická karta: ovládač neodpovedá ({why})"));
    }
    let what = match clocks.state {
        GpuClocksState::Refused => "takty sa nedajú držať",
        GpuClocksState::Throttled => "karta spomaľuje sama",
        _ => return None,
    };
    let why = clocks.error.as_deref().unwrap_or("bez udania dôvodu");
    Some(format!("Grafická karta: {what} ({why})"))
}

/// Where an output leads, as its own settings name it: a VBAN output's
/// receivers, a Dante output's own device, an ASIO output's driver.
fn output_to(o: &OutputStatus) -> String {
    let vban = o
        .vban
        .as_ref()
        .and_then(|v| v.targets.first())
        // `host:port` as configured: the Map knows the host.
        .map(|t| match t.target.rsplit_once(':') {
            Some((host, _)) => host.to_string(),
            None => t.target.clone(),
        });
    let card = o.asio.as_ref().map(|a| a.driver.clone());
    vban.or(card)
        .filter(|to| !to.is_empty())
        .unwrap_or_else(|| o.name.clone())
}

fn output_link(o: &OutputStatus) -> Link {
    let problems: Vec<String> = output_problem(o).into_iter().collect();
    let running = o.state == STATE_RUNNING;
    // A VBAN output's figure is its set delay, without the receiver's part:
    // not a leg's latency. A card's 0 is "not measured yet".
    let measured = running && o.kind != "vban" && o.latency_ms > 0.0;
    Link {
        id: o.id.clone(),
        to: output_to(o),
        kind: o.kind,
        direction: "down",
        health: if problems.is_empty() {
            Health::Ok
        } else {
            Health::Warn
        },
        problems,
        detail: format!("{} · {} · zisk {} dB", o.name, o.state, o.gain_db),
        latency_ms: measured.then_some(o.latency_ms),
    }
}

/// Whether `SP-program` goes out now.
fn goes_out(facts: &Facts) -> bool {
    facts.last_wire_stamp_100ns != 0
        && facts.now_100ns - facts.last_wire_stamp_100ns <= OUTPUT_STALE_100NS
}

/// The status of `facts`.
pub fn status(facts: Facts) -> Status {
    let out = goes_out(&facts);
    let mut problems: Vec<String> = Vec::new();
    // Nothing goes out: that nobody receives it is no news.
    let ndi_problem = if out {
        facts.degraded_reason.map(degraded_sk)
    } else {
        Some(NO_OUTPUT)
    };
    problems.extend(ndi_problem.map(str::to_string));
    problems.extend(facts.source_problem);
    problems.extend(facts.outputs.iter().filter_map(output_problem));
    problems.extend(
        facts
            .outputs_problems
            .iter()
            .map(|p| format!("Uložený zvukový výstup sa nedá prečítať: {p}")),
    );
    problems.extend(facts.environment.iter().map(|p| format!("Prostredie: {p}")));
    problems.extend(gpu_problem(&facts.gpu_clocks, facts.gpu_hung.as_deref()));
    if facts.machine_name.is_none() {
        problems.push("Názov počítača v rigu nie je známy: treba ho nastaviť".to_string());
    }
    let ndi = Link {
        id: "ndi-sp-program".to_string(),
        to: PROGRAM_NDI_NAME.to_string(),
        kind: "ndi",
        direction: "down",
        health: match (out, ndi_problem) {
            (false, _) => Health::Bad,
            (true, Some(_)) => Health::Warn,
            (true, None) => Health::Ok,
        },
        problems: ndi_problem.map(str::to_string).into_iter().collect(),
        detail: format!("prijímače: {}", facts.receivers),
        latency_ms: None,
    };
    let enabled = facts.outputs.iter().filter(|o| o.enabled);
    let links = std::iter::once(ndi)
        .chain(enabled.map(output_link))
        .collect();
    let health = match (out, problems.is_empty()) {
        (false, _) => Health::Bad,
        (true, false) => Health::Warn,
        (true, true) => Health::Ok,
    };
    let addresses = facts.addresses;
    Status {
        app: APP,
        version: sp_core::config::VERSION,
        run_id: facts.run_id,
        contract: CONTRACT,
        health,
        problems,
        machine: facts.machine_name.map(|name| Machine { name, addresses }),
        state: "on",
        switchable: false,
        links,
    }
}

#[cfg(test)]
#[path = "status_tests.rs"]
pub(crate) mod tests;
