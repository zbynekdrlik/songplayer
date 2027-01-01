//! #285: the native Dante output. SongPlayer's own Dante device
//! (dstack's `dlink`, threads in this process, no driver and no DVS) behind
//! the [`AsioDevice`] seam, so `asio_out`'s worker, its ring, its drift servo
//! and its status serve it unchanged: the stack's `dstack-engine` thread calls
//! [`RingProcess`] once per block as a driver's buffer switch would, on the
//! Dante media clock.
//!
//! Two TX channels on dlink's defaults: 24-bit, block 128, a 15 ms budget, a
//! pump margin of 2/5 of the budget, its PC's main audio (#448). The worker writes the
//! program's 48 kHz; the device runs at the network's rate and dlink converts
//! on the device's clock (`Config::network_rate`, #285 step 2, dstack #90).
//! #449: two RX channels beside them; their blocks go to `dante_in`.
//! The stack pulls and never stretches time; the servo keeps the ring's fill.
//! Without PTP the pump paces itself and drops its outputs, and the device
//! keeps announcing: the stack starts sending once the clock is ready.
//!
//! `Link::start` sets up and starts in one call, so a device the stack refuses
//! (a name, an address no adapter holds) fails the seam's `start`, not `open`.
//!
//! #382: an output that names its network adapter runs on the address that
//! adapter holds ([`DantePlace::Nic`], `dante_guard::leg`). `open` looks it
//! up, so a missing one is a calm wait (`Reason::Place`); `poll` follows it:
//! gone, the device keeps running and is back with it; another one, the
//! output starts again there. An address that is not the entry's `ip` counts
//! only once it has held for `leg::SETTLE`, and the entry's own is gone back
//! to. dlink's own `Place::Iface` neither follows nor
//! waits.

use std::net::{Ipv4Addr, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use dlink::Clock as ClockSource;
use dlink::{Block, Config, HostError, Link, Map, Media, Place, Ports, Process, Stopped};
use dstack::ctl;
use serde::Deserialize;
use sp_core::audio_outputs::{OutputEntry, PROGRAM_RATE, effective_rate};
use sp_core::dante_status::{DanteFigures, LateWake, MediaThread};
use tracing::{info, warn};

use crate::dante_guard::leg::{self, Follow, Iface, NoPlace, Settle};
use crate::playback::asio_format::AsioSample;
use crate::playback::asio_hold::{DriverHold, DriverHolds};
use crate::playback::asio_out::{AsioDevice, Opened, Started};
use crate::playback::asio_state::{DeviceEvents, Reason};
use crate::playback::dante_in::{self, DanteIn};
use crate::playback::dante_slots;

/// The largest block the stack's pump runs (its `block` setting).
const MAX_BLOCK: usize = 256;
const DANTE_CHANNELS: usize = 2;

static DATA_DIR: OnceLock<PathBuf> = OnceLock::new();

/// Where the device keeps its config and state (startup, once).
pub fn set_data_dir(dir: PathBuf) {
    let _ = DATA_DIR.set(dir);
}

/// Where on this PC the device serves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DantePlace {
    /// The entry's `dante.ip`, as it is.
    Ip(Ipv4Addr),
    /// The address the adapter `name` holds; `ip` picks one of several.
    Nic { name: String, ip: Option<Ipv4Addr> },
}

/// The PC's addresses, shared as the guard read them.
type IfaceList = Arc<Vec<Iface>>;
type ReadAddresses = dyn Fn() -> Option<IfaceList> + Send;
type AdapterExists = dyn Fn(&str) -> Option<bool> + Send;
type Clock = dyn Fn() -> Instant + Send;

/// How the device learns this PC's addresses (#382): the guard's last read,
/// at most a second old, so the output's thread never lists the interfaces
/// itself.
pub struct Adapters {
    /// The same `Arc` while nothing changed; `None` before the first read.
    pub addresses: Box<ReadAddresses>,
    /// Whether Windows knows the adapter (`leg::adapter_exists`).
    pub exists: Box<AdapterExists>,
    pub now: Box<Clock>,
}

impl Adapters {
    fn of_this_pc() -> Self {
        Self {
            addresses: Box::new(|| crate::dante_guard::global().adapters()),
            exists: Box::new(leg::adapter_exists),
            now: Box::new(Instant::now),
        }
    }
}

/// What the device is built from.
#[derive(Clone, Debug, PartialEq)]
pub struct DanteParams {
    pub device: String,
    pub place: DantePlace,
    /// The Dante latency the entry asks for, ms (#334); `None` = the stack's
    /// own, or what Dante Controller set.
    pub latency_ms: Option<u32>,
    /// The rate the worker writes: the program's (#285 step 2).
    pub rate: u32,
    /// The rate the device runs at on the network; dlink converts between
    /// the two on the device's clock when they differ.
    pub network_rate: u32,
    pub dir: PathBuf,
    pub clock: ClockSource,
    /// The device's control ports and process id. `None` (the output's):
    /// `open` takes the first dstack slot free on its address (#324,
    /// `dante_slots`), Dante's defaults (ARC 4440, CMC 8800, flows 4455,
    /// process 0) when none is. A test device takes a slot of its own
    /// (#323), so the devices of parallel test processes never meet.
    pub ports: Option<(Ports, u16)>,
}

impl DanteParams {
    /// The params of a validated entry on a network at `network_rate`.
    pub fn for_entry(entry: &OutputEntry, network_rate: u32) -> Result<Self, String> {
        let dest = entry
            .dante
            .as_ref()
            .ok_or_else(|| "not a Dante entry".to_string())?;
        let ip = dest.ip.parse();
        let place = match dest.nic() {
            Some(name) => DantePlace::Nic {
                name: name.to_string(),
                ip: ip.ok(),
            },
            None => DantePlace::Ip(ip.map_err(|_| "not an IPv4 address".to_string())?),
        };
        let base = DATA_DIR.get().map_or(Path::new("."), PathBuf::as_path);
        Ok(Self {
            device: dest.device.clone(),
            place,
            latency_ms: dest.latency_ms,
            rate: PROGRAM_RATE,
            network_rate: effective_rate(entry.rate, network_rate),
            dir: base.join("dante"),
            clock: ClockSource::Linked,
            ports: None,
        })
    }

    /// dlink's TX path at the worker's rate, frames: the app hand-off (its
    /// work margin and the rate converter's TX delay) and the Dante latency
    /// the device advertises, which its receivers play at. `advertised_ns`:
    /// the running device's, which Dante Controller can change (kept in the
    /// state file); `None` before a start, the config's own.
    fn latency_frames(&self, advertised_ns: Option<u64>) -> u64 {
        let path_ns = self.config().split().map_or(dlink::REFERENCE_PATH_NS, |s| {
            s.tx_handoff_ns + advertised_ns.unwrap_or(s.latency_ns)
        });
        u64::from(self.rate) * path_ns / 1_000_000_000
    }

    /// The device's block at the worker's rate, frames (rounded up).
    fn app_block(&self, device_block: u64) -> u32 {
        let num = device_block * u64::from(self.rate);
        let den = u64::from(self.network_rate.max(1));
        u32::try_from(num.div_ceil(den)).unwrap_or(u32::MAX)
    }

    /// The device for the stack. Dante Controller's changes live in the
    /// state file, and the channels carry DVS's names: a receiver subscribed
    /// to `01@resolume-snv` needs no change.
    pub fn config(&self) -> Config {
        self.config_on(self.ports)
    }

    /// [`Self::config`] on `ports` (`None`: Dante's defaults).
    fn config_on(&self, ports: Option<(Ports, u16)>) -> Config {
        let config = Config::new(self.device.clone(), self.dir.join("state.toml"))
            .tx(["01", "02"])
            .rx(dante_in::CHANNELS)
            .sample_rate(self.rate)
            .network_rate(self.network_rate)
            // #448: where MMCSS is off (every dasio PC) only this lifts the
            // media threads above Arena and the other programs.
            .main_audio(true)
            .product("New Level", "SongPlayer");
        // #334: the entry's Dante latency P is dlink's network latency (its
        // 1 ms) + the receive buffer.
        let config = match self.latency_ms {
            Some(ms) => config.receive_buffer_ns(
                (u64::from(ms) * 1_000_000).saturating_sub(dlink::NETWORK_LATENCY_NS),
            ),
            None => config,
        };
        match ports {
            Some((ports, id)) => config.ports(ports).process_id(id),
            None => config,
        }
    }
}

/// The fields of the stack's status line that `outputs[i].dante` shows (its
/// flags are 0 or 1).
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct StatusLine {
    clock: ClockLine,
    /// #357: `service` / `service_down` / `process` (dstack v0.6.299+).
    mdns_via: Option<String>,
    /// #424: records under another name (dstack v1.0.1+).
    mdns_renamed: Vec<RenamedLine>,
    tx: Vec<FlowLine>,
    engine: EngineLine,
}

#[derive(Debug, Deserialize)]
struct RenamedLine {
    now: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ClockLine {
    ready: u8,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct FlowLine {
    live: u8,
    late_bins: Vec<u64>,
    late_max_us: u64,
    send_max_us: u64,
    /// #411: packets refused after their retries (lost).
    send_errors: u64,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct EngineLine {
    late: u64,
    missed: u64,
    overruns: u64,
    rebootstraps: u64,
    rebootstraps_late: u64,
    rebootstraps_clock_back: u64,
    rebootstraps_reanchor: u64,
    rebootstraps_retime: u64,
    wake_behind_max_us: u64,
    wake_behind_minute_max_us: Option<u64>,
    wake_behind_buckets: Vec<u64>,
    late_wakes: u64,
    late_wakes_recent: Vec<WakeLine>,
    threads: Vec<MediaThread>,
}

/// One of the pump's late wakes (its `rebootstrap` flag 0 or 1).
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct WakeLine {
    unix_ms: u64,
    behind_us: u64,
    rebootstrap: u8,
}

/// The stack's status line (`ctl::status`, what `Link::status` returns) as
/// the dashboard's figures: its TX flows' bins summed, their maxima taken, a
/// flow that ended included. `None` for a line that does not read.
pub fn figures_of(line: &str) -> Option<DanteFigures> {
    let line: StatusLine = serde_json::from_str(line).ok()?;
    let e = line.engine;
    let mut f = DanteFigures {
        clock_ready: line.clock.ready != 0,
        pump_late: e.late,
        pump_missed: e.missed,
        pump_overruns: e.overruns,
        pump_rebootstraps: e.rebootstraps,
        pump_rebootstraps_late: e.rebootstraps_late,
        pump_rebootstraps_clock_back: e.rebootstraps_clock_back,
        pump_rebootstraps_reanchor: e.rebootstraps_reanchor,
        pump_rebootstraps_retime: e.rebootstraps_retime,
        wake_behind_max_us: e.wake_behind_max_us,
        wake_behind_minute_max_us: e.wake_behind_minute_max_us,
        wake_behind_buckets: e.wake_behind_buckets,
        late_wakes: e.late_wakes,
        late_wakes_recent: e
            .late_wakes_recent
            .into_iter()
            .map(|w| LateWake {
                unix_ms: w.unix_ms,
                behind_us: w.behind_us,
                rebootstrap: w.rebootstrap != 0,
            })
            .collect(),
        threads: e.threads,
        mdns_via: line.mdns_via,
        mdns_renamed: line.mdns_renamed.into_iter().map(|r| r.now).collect(),
        ..DanteFigures::default()
    };
    for flow in &line.tx {
        f.live_flows += u32::from(flow.live != 0);
        f.late_max_us = f.late_max_us.max(flow.late_max_us);
        f.send_max_us = f.send_max_us.max(flow.send_max_us);
        f.tx_send_errors += flow.send_errors;
        // As long as the longest flow's (a `<` guard here had an
        // equivalent `<=` mutant: resizing to the same length is a no-op).
        let bins = f.late_bins.len().max(flow.late_bins.len());
        f.late_bins.resize(bins, 0);
        for (sum, n) in f.late_bins.iter_mut().zip(&flow.late_bins) {
            *sum += n;
        }
    }
    Some(f)
}

/// The running device's media and its ports, for the status: the worker
/// sets them at the start and clears them at the close, `GET
/// /api/v1/program` reads them. Nothing on the audio path takes this lock.
#[derive(Clone, Default)]
pub struct DanteLink(Arc<Mutex<Option<Running>>>);

/// A running device's media, its control ports + process id and its address.
type Running = (Arc<Media>, (Ports, u16), Ipv4Addr);

impl DanteLink {
    fn set(&self, running: Option<Running>) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = running;
    }

    /// The stack's figures now, with the device's ports and address; `None`
    /// while no device runs.
    pub fn figures(&self) -> Option<DanteFigures> {
        let (media, ports, ip) = self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()?;
        figures_of(&ctl::status(&media)).map(|f| with_ports(f, ports, ip))
    }
}

/// `f` with the device's control ports, process id (#324) and address (#382).
fn with_ports(f: DanteFigures, (ports, id): (Ports, u16), ip: Ipv4Addr) -> DanteFigures {
    DanteFigures {
        arc: ports.arc,
        cmc: ports.cmc,
        flows: ports.flows,
        process_id: id,
        ip: ip.to_string(),
        ..f
    }
}

/// What the media thread counts and the worker reads.
#[derive(Debug, Default)]
pub struct Counts {
    consumed: AtomicU64,
    underruns: AtomicU64,
    blocks: AtomicU64,
    primed: AtomicBool,
}

/// The stack's callback: the ring's interleaved stereo into the two outputs,
/// the two inputs to `dante_in`.
/// Allocates, locks and logs nothing, as a buffer switch.
pub struct RingProcess {
    ring: rtrb::Consumer<f32>,
    scratch: Vec<f32>,
    counts: Arc<Counts>,
    heard: Option<dante_in::Writer>,
}

impl RingProcess {
    pub fn new(ring: rtrb::Consumer<f32>, counts: Arc<Counts>) -> Self {
        Self {
            ring,
            scratch: vec![0.0; MAX_BLOCK * DANTE_CHANNELS],
            counts,
            heard: None,
        }
    }

    /// What the device receives goes to `writer`.
    pub fn heard_by(mut self, writer: dante_in::Writer) -> Self {
        self.heard = Some(writer);
        self
    }
}

impl Process for RingProcess {
    fn process(&mut self, block: &mut Block<'_>) {
        if let Some(heard) = &mut self.heard {
            heard.take(block.input(0), block.input(1));
        }
        let frames = block.frames();
        let want = (frames * DANTE_CHANNELS).min(self.scratch.len());
        // Whole frames only (dstack#371): half a frame in the ring (its
        // writer between left and right) waits for the next block, so the
        // channels never swap.
        let whole = self.ring.slots() / DANTE_CHANNELS * DANTE_CHANNELS;
        let got = self
            .ring
            .pop_partial_slice(&mut self.scratch[..want.min(whole)])
            .0
            .len();
        self.scratch[got..want].fill(0.0);
        for ch in 0..DANTE_CHANNELS {
            let out = block.output(ch);
            for (i, sample) in out.iter_mut().enumerate() {
                *sample = f64::from(
                    self.scratch
                        .get(i * DANTE_CHANNELS + ch)
                        .copied()
                        .unwrap_or(0.0),
                );
            }
        }
        if got < want && self.counts.primed.load(Ordering::Relaxed) {
            self.counts.underruns.fetch_add(1, Ordering::Relaxed);
        }
        self.counts
            .consumed
            .fetch_add(frames as u64, Ordering::Relaxed);
        self.counts.blocks.fetch_add(1, Ordering::Relaxed);
    }
}

/// One line per change of the named adapter's address. `mutants::skip`: it
/// only logs.
#[cfg_attr(test, mutants::skip)]
fn log_follow(before: Option<Follow>, now: Follow, nic: &str, at: Ipv4Addr) {
    match (before, now) {
        (_, Follow::Moved) => {
            info!(%nic, %at, "dante output: the network adapter holds another address; the output starts on it once it has held for 5 s");
        }
        (Some(Follow::Gone), Follow::Held) => {
            info!(%nic, %at, "dante output: the network adapter has its address back");
        }
        (None | Some(Follow::Held), Follow::Gone) => {
            warn!(%nic, %at, "dante output: the network adapter lost its address; the device keeps running and waits for it");
        }
        _ => {}
    }
}

/// The stack's refusal as the worker's reason, a refused port named with
/// its holder where Windows can tell (#324): `holder` answers a port's
/// `(pid, image)`.
fn reason(e: HostError, holder: impl Fn(u16) -> Option<(u32, String)>) -> Reason {
    match e {
        HostError::Setup(text) => Reason::Refused(dante_slots::holder_text(&text, holder)),
        HostError::Run(text) => Reason::Failed(dante_slots::holder_text(&text, holder)),
    }
}

/// The Dante device this process holds. A rebuilt entry's successor starts
/// while the old worker still stops, and one device binds the Dante ports on
/// its address and announces its name. The list allows one Dante entry
/// (`MAX_DANTE_OUTPUTS`), so the hold has one name.
static HELD: DriverHolds = DriverHolds::new();
const HOLD_NAME: &str = "dante";

/// The ports of a device whose stack was still stopping after dlink's stop
/// wait (#324): its successor takes the same ports, so it fails its start
/// on them and retries on the backoff until they are free, never moving to
/// another slot beside a device of ours that still announces the name.
/// Cleared by the next device that starts, or dropped when a start on them
/// is refused on a port another program holds (`keep_lingering`), so the
/// next open probes a free slot.
static LINGERING: Mutex<Option<(Ports, u16)>> = Mutex::new(None);

fn lingering() -> std::sync::MutexGuard<'static, Option<(Ports, u16)>> {
    LINGERING.lock().unwrap_or_else(|e| e.into_inner())
}

/// The output's device on its worker thread.
pub struct DanteDevice {
    params: DanteParams,
    config: Option<Config>,
    running: Option<Link>,
    counts: Arc<Counts>,
    link: DanteLink,
    /// Where what it receives goes (#449).
    input: Arc<DanteIn>,
    /// The Dante latency the running device advertised at the last poll, ns.
    advertised_ns: Option<u64>,
    /// From `open` until after the stack stopped.
    hold: Option<DriverHold<'static>>,
    /// The ports `open` chose (#324): a slot's, `None` for Dante's defaults.
    chosen: Option<(Ports, u16)>,
    /// Where they came from.
    source: dante_slots::Source,
    adapters: Adapters,
    /// The address `open` chose, until the close.
    at: Option<Ipv4Addr>,
    /// The PC's addresses the running device was last judged by, and how
    /// (`None`: not judged yet).
    seen: Option<(IfaceList, Follow)>,
    /// The named adapter's addresses, across a close and the next open.
    settle: Settle,
}

impl DanteDevice {
    pub fn new(params: DanteParams) -> Self {
        Self::linked(params, DanteLink::default())
    }

    /// A device whose status reads through `link`.
    pub fn linked(params: DanteParams, link: DanteLink) -> Self {
        Self {
            params,
            config: None,
            running: None,
            counts: Arc::default(),
            link,
            input: dante_in::global().clone(),
            advertised_ns: None,
            hold: None,
            chosen: None,
            source: dante_slots::Source::Defaults,
            adapters: Adapters::of_this_pc(),
            at: None,
            seen: None,
            settle: Settle::default(),
        }
    }

    /// The same device over `adapters` (the tests' scripted PC).
    #[cfg(test)]
    fn with_adapters(mut self, adapters: Adapters) -> Self {
        self.adapters = adapters;
        self
    }

    /// The same device, received by `input` (the tests' own).
    #[cfg(test)]
    fn received_by(mut self, input: Arc<DanteIn>) -> Self {
        self.input = input;
        self
    }

    /// The address to serve on now.
    fn look_up(&mut self) -> Result<Ipv4Addr, NoPlace> {
        let (nic, preferred) = match &self.params.place {
            DantePlace::Ip(ip) => return Ok(*ip),
            DantePlace::Nic { name, ip } => (name, *ip),
        };
        let list = (self.adapters.addresses)().unwrap_or_default();
        let now = (self.adapters.now)();
        self.settle.read(nic, &list, now);
        match leg::pick(nic, preferred, &list) {
            Err(NoPlace::NoAddress { nic }) if (self.adapters.exists)(&nic) == Some(false) => {
                Err(NoPlace::NoAdapter {
                    nic,
                    present: leg::names(&list),
                })
            }
            Ok(ip) if preferred != Some(ip) && !self.settle.settled(now) => {
                Err(NoPlace::Settling {
                    nic: nic.clone(),
                    ip,
                })
            }
            // Windows lists a new address before a socket can bind it.
            Ok(ip) if !leg::usable(ip) => Err(NoPlace::NoAddress { nic: nic.clone() }),
            answer => answer,
        }
    }

    /// Whether the running device belongs on another address of the named
    /// adapter, whose addresses have settled (judged once per change of the
    /// PC's addresses).
    fn moved(&mut self) -> bool {
        let (DantePlace::Nic { name, ip }, Some(at)) = (&self.params.place, self.at) else {
            return false;
        };
        let Some(list) = (self.adapters.addresses)() else {
            return false;
        };
        let last = self.seen.as_ref().map(|(_, follow)| *follow);
        if self
            .seen
            .as_ref()
            .is_some_and(|(l, _)| Arc::ptr_eq(l, &list))
        {
            return last == Some(Follow::Moved) && self.settle.settled((self.adapters.now)());
        }
        self.settle.read(name, &list, (self.adapters.now)());
        let now = leg::follow(name, *ip, at, &list);
        log_follow(last, now, name, at);
        self.seen = Some((list, now));
        now == Follow::Moved && self.settle.settled((self.adapters.now)())
    }

    /// The control ports and process id the device opened on: the chosen
    /// slot's, else Dante's defaults (slot 0).
    pub fn ports(&self) -> (Ports, u16) {
        dante_slots::effective(self.chosen)
    }
}

impl DanteDevice {
    /// After a refused start on ports a stopping predecessor left: another
    /// program holding the refused port (`holder_pid`) drops them, so the
    /// next open probes a free slot (#324).
    fn after_refusal(&self, e: &HostError, holder_pid: impl Fn(u16) -> Option<u32>) {
        let (HostError::Setup(text) | HostError::Run(text)) = e;
        if self.source == dante_slots::Source::Lingering
            && !dante_slots::keep_lingering(text, holder_pid, std::process::id())
        {
            warn!(%text, "dante output: another program holds the ports left by the stopping device; the next open takes a free slot");
            *lingering() = None;
        }
    }

    /// The seam's `start`, `holder` answering a refused port's holder as
    /// `(pid, image)` (`dante_slots::port_holder` in production).
    fn start_with(
        &mut self,
        ring: rtrb::Consumer<f32>,
        holder: impl Fn(u16) -> Option<(u32, String)>,
    ) -> Result<Started, Reason> {
        let config = self
            .config
            .take()
            .ok_or_else(|| Reason::Failed("the Dante device is not open".into()))?;
        self.counts = Arc::default();
        let process =
            RingProcess::new(ring, Arc::clone(&self.counts)).heard_by(self.input.writer());
        let map = Map {
            rx: vec![0, 1],
            tx: vec![0, 1],
        };
        let at = self
            .at
            .ok_or_else(|| Reason::Failed("the Dante device has no address".into()))?;
        let place = Place::Ip(at);
        let running = match Link::start_on(&config, &place, map, process, self.params.clock) {
            Ok(running) => running,
            Err(e) => {
                self.after_refusal(&e, |port| holder(port).map(|(pid, _)| pid));
                return Err(reason(e, &holder));
            }
        };
        *lingering() = None;
        let (ports, id) = self.ports();
        info!(
            ip = %at,
            place = ?self.params.place,
            rate = self.params.rate,
            network_rate = self.params.network_rate,
            arc = ports.arc,
            cmc = ports.cmc,
            flows = ports.flows,
            process_id = id,
            source = self.source.name(),
            "dante output: device announced"
        );
        self.link
            .set(Some((Arc::clone(running.media()), self.ports(), at)));
        self.input.device(Some(Arc::clone(running.media())));
        self.advertised_ns = Some(running.media().tx.advertised_latency_ns());
        self.running = Some(running);
        Ok(Started {
            output_latency_frames: self.output_latency_frames(),
            loop_inputs: 0,
        })
    }
}

impl AsioDevice for DanteDevice {
    fn open(&mut self, _driver: &str, _channels: [u32; 2]) -> Result<Opened, Reason> {
        std::fs::create_dir_all(&self.params.dir)
            .map_err(|e| Reason::Failed(format!("the Dante device's directory: {e}")))?;
        let config = self.params.config();
        let device = config
            .device()
            .map_err(|problems| Reason::Refused(problems.join("; ")))?;
        let at = self.look_up().map_err(Reason::Place)?;
        self.hold = Some(HELD.claim(HOLD_NAME).ok_or(Reason::Held)?);
        // #324: the slot is probed only now, with the hold: a predecessor of
        // ours has stopped and given its ports back (or, still stopping,
        // left them to its successor: `LINGERING`).
        let left = *lingering();
        (self.chosen, self.source) = dante_slots::choose(at, self.params.ports, left, |at| {
            UdpSocket::bind(at).is_ok()
        });
        self.config = Some(self.params.config_on(self.chosen));
        self.at = Some(at);
        self.seen = None;
        Ok(Opened {
            rate: f64::from(self.params.rate),
            buffer_frames: self.params.app_block(device.block),
            out_channels: DANTE_CHANNELS as u32,
            sample: AsioSample::Float32,
        })
    }

    fn start(&mut self, ring: rtrb::Consumer<f32>) -> Result<Started, Reason> {
        let at = self.at;
        self.start_with(ring, |port| dante_slots::port_holder(at?, port))
    }

    fn poll(&mut self) -> DeviceEvents {
        let mut events = DeviceEvents {
            callbacks: self.counts.blocks.load(Ordering::Relaxed),
            ..DeviceEvents::default()
        };
        if let Some(run) = &self.running {
            // Dante Controller set another latency: the worker reads it.
            let advertised = Some(run.media().tx.advertised_latency_ns());
            events.latencies_changed = advertised != self.advertised_ns;
            self.advertised_ns = advertised;
            let view = run.media().engine().unwrap_or_default();
            events.overloads = view.overruns;
            if let Some(why) = run.ended() {
                warn!(%why, "dante output: the device ended");
                events.reset = true;
            }
            events.address_changed = self.moved();
        }
        events
    }

    fn consumed_frames(&self) -> u64 {
        self.counts.consumed.load(Ordering::Relaxed)
    }

    fn underruns(&self) -> u64 {
        self.counts.underruns.load(Ordering::Relaxed)
    }

    fn mark_primed(&mut self) {
        self.counts.primed.store(true, Ordering::Relaxed);
    }

    fn output_latency_frames(&self) -> u32 {
        u32::try_from(self.params.latency_frames(self.advertised_ns)).unwrap_or(u32::MAX)
    }

    fn close(&mut self) {
        self.link.set(None);
        self.input.device(None);
        self.config = None;
        self.at = None;
        self.seen = None;
        self.advertised_ns = None;
        if let Some(run) = self.running.take() {
            let stopped = run.stop();
            info!(?stopped, "dante output: device stopped");
            if matches!(stopped, Stopped::StillRunning) {
                // Left to end, and dlink gives no handle to wait on. The output
                // must come back without a restart: a successor that finds the
                // ports still bound fails its start and retries on the backoff.
                warn!("dante output: the stack is still stopping after dlink's stop wait");
                *lingering() = Some(self.ports());
            }
        }
        // After the stop: the hold covers the ports and the name until then.
        self.hold = None;
    }
}

impl Drop for DanteDevice {
    /// A dropped `Link` does not stop its stack, so a worker's panic stops it here.
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
#[path = "dante_device_tests.rs"]
mod tests;
