//! #285: a running Dante output's figures and texts. The output runs on the
//! ASIO worker (`asio_out`), so its servo figures are `AsioFigures`; this
//! module adds the stack's own (`outputs[i].dante`) and words every chip and
//! reason for an output that has no card and no driver.

use serde::{Deserialize, Serialize};

use crate::asio_resampling::{
    AsioFigures, Chip, asio_resampling_chips, asio_state_chips, khz_sk, tenths_sk,
};
use crate::audio_outputs::PROGRAM_RATE;

/// `outputs[i].dante`: dstack's status line, its TX flows summed.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct DanteFigures {
    /// The media clock runs: dantesync answers and PTP is locked.
    pub clock_ready: bool,
    /// The flows a receiver holds now.
    pub live_flows: u32,
    /// Packets by how late they left: under 0.25, 0.5, 1, 2, 5 ms, and more.
    pub late_bins: Vec<u64>,
    pub late_max_us: u64,
    pub send_max_us: u64,
    /// #411: packets the stack refused after their retries, every TX
    /// slot's (an ended flow's included): lost audio.
    pub tx_send_errors: u64,
    pub pump_late: u64,
    pub pump_missed: u64,
    pub pump_overruns: u64,
    /// #325 (dstack #281, v0.6.127): the pump's re-bootstraps, all of them
    /// and by cause (more than its margin W behind, the clock went back, a
    /// re-anchor off the block grid, a new device latency); the causes add
    /// up to the whole.
    pub pump_rebootstraps: u64,
    pub pump_rebootstraps_late: u64,
    pub pump_rebootstraps_clock_back: u64,
    pub pump_rebootstraps_reanchor: u64,
    pub pump_rebootstraps_retime: u64,
    /// How late the pump woke, the most since the start.
    pub wake_behind_max_us: u64,
    /// The same over the last whole minute; `None` before the first.
    pub wake_behind_minute_max_us: Option<u64>,
    /// Wakes by how late: under 0.5, 1, 2, 5, 10, 20, 50 ms, and more.
    pub wake_behind_buckets: Vec<u64>,
    /// Wakes one block or more behind.
    pub late_wakes: u64,
    /// The last 32 of them, oldest first.
    pub late_wakes_recent: Vec<LateWake>,
    /// The stack's media threads and the scheduling each took.
    pub threads: Vec<MediaThread>,
    /// #324: the device's control ports and process id, from the first
    /// free dstack slot on its address (slot k: ARC 4440 + k, CMC 8800 + k,
    /// flows 4455 + k, process id k); Dante's defaults (slot 0) when none
    /// was free.
    pub arc: u16,
    pub cmc: u16,
    pub flows: u16,
    pub process_id: u16,
    /// #382: the address the device runs on (an output on a named adapter
    /// follows that adapter's); empty from a server before it.
    pub ip: String,
    /// #357 (dstack#612): how the device's Dante mDNS goes out: `service`
    /// (through the PC's `dmdns` hub, so no mDNS of SongPlayer's own on
    /// the Dante leg), `service_down` (a hub was linked and is gone) or
    /// `process` (its own daemon); `None` from a stack that does not say.
    pub mdns_via: Option<String>,
    /// #424 (dstack v1.0.1): the names the device's records are announced
    /// under because another device holds their own; empty while none is.
    pub mdns_renamed: Vec<String>,
}

impl DanteFigures {
    /// The name the device goes under while another holds its own
    /// (`mdns_renamed`; `01@songplayer-snv (2)._netaudio-chan._udp.local.` is
    /// one of its records).
    pub fn other_name(&self) -> Option<&str> {
        let record = self.mdns_renamed.first()?;
        let name = record.split("._").next().unwrap_or(record);
        let name = name.trim_end_matches(".local.");
        name.rsplit('@').next()
    }
}

/// One late wake of the Dante pump (`late_wakes_recent`).
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct LateWake {
    /// When, UTC ms.
    pub unix_ms: u64,
    pub behind_us: u64,
    /// The pump re-bootstrapped at it (skipped blocks: silence).
    pub rebootstrap: bool,
}

/// One media thread of the Dante stack (`threads`).
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct MediaThread {
    /// `pump`, `tx`, `tx_relay` or `rx`.
    pub thread: String,
    /// `mmcss_high`, `mmcss_joined_priority_refused`, `highest`,
    /// `sched_fifo`, `realtime`, `normal` or `refused`.
    pub scheduling: String,
    /// MMCSS's task index; `None` outside MMCSS.
    pub mmcss_task: Option<u32>,
}

const CLOCK_TIP: &str = "Hodiny siete Dante: MediaPlayer ich sleduje priamo v sieti, pri štarte mu ich môže dať dsync. Bez nich zariadenie ostáva ohlásené v sieti, ale neposiela zvuk.";
const NAME_TIP: &str = "Meno tohto výstupu má v sieti Dante iné zariadenie, preto je ohlásený pod iným a príjemcovia ho nenájdu.";
const FLOWS_TIP: &str =
    "Koľko prúdov zvuku odoberá zariadenie v sieti Dante (nastavuje sa v Dante Controlleri).";
const LATE_TIP: &str = "Najväčšie oneskorenie paketu pri odchode a najdlhšie jedno odoslanie, odkedy výstup beží. Musí ostať hlboko pod latenciou zariadenia.";
const CONVERSION_TIP: &str = "Prevod frekvencie: program MediaPlayera má 48 kHz a MediaPlayer ho tak posiela zariadeniu Dante; na frekvenciu siete ho prevádza zariadenie Dante samo, pevným pomerom na hodinách siete. MediaPlayer len plynulo dorovnáva rozdiel hodín (korekcia).";
const NO_CONVERSION_TIP: &str = "Prevod frekvencie: program MediaPlayera aj sieť Dante bežia na 48 kHz, nič sa neprevádza. MediaPlayer len plynulo dorovnáva rozdiel hodín (korekcia).";
const LOST_TIP: &str = "Pakety zvuku, ktoré sieť ani po opakovaní neprijala (napr. sieťová karta Dante bez adresy), odkedy výstup beží: stratený zvuk.";
const PUMP_TIP: &str = "Bloky zvuku, ktoré vlákno zariadenia spracovalo neskoro, vynechalo alebo nestihlo, odkedy výstup beží.";

/// The ASIO chips' phrases for a card or a driver, as a Dante output's, whole
/// so the grammar holds (`karta` is feminine, `zariadenie` neuter).
const WORDS: [(&str, &str); 10] = [
    ("výstup z karty", "výstup do siete Dante"),
    (
        "Koľkokrát karta nedostala",
        "Koľkokrát zariadenie Dante nedostalo",
    ),
    ("v zásobníku karty", "v zásobníku zariadenia Dante"),
    (
        "Koľkokrát ovládač karty (ASIO) požiadal",
        "Koľkokrát zariadenie Dante požiadalo",
    ),
    ("ovládač sa nezatvára", "zariadenie sa nezatvára"),
    ("hodiny karty", "hodiny siete Dante"),
    ("s kartou", "so sieťou Dante"),
    (
        "resynchronizácie ovládača",
        "resynchronizácie zariadenia Dante",
    ),
    ("karta voči", "sieť Dante voči"),
    ("karta ", "sieť Dante "),
];

fn dante_words(text: &str) -> String {
    WORDS
        .iter()
        .fold(text.to_string(), |t, (from, to)| t.replace(from, to))
}

fn worded(chips: Vec<Chip>) -> Vec<Chip> {
    chips
        .into_iter()
        .map(|c| Chip {
            key: c.key,
            text: dante_words(&c.text),
            title: c.title.as_deref().map(dante_words),
        })
        .collect()
}

fn chip(key: &'static str, text: String, title: &str) -> Chip {
    Chip {
        key,
        text,
        title: Some(title.to_string()),
    }
}

/// `us` as ms to tenths, unsigned.
fn ms_sk(us: u64) -> String {
    tenths_sk(us as f64 / 1_000.0)
}

/// The first line: the ASIO worker's chips, then the clock, the flows, the
/// lateness (only when the stack answered), and the pump once it slipped.
pub fn dante_state_chips(state: &str, f: &AsioFigures, d: Option<&DanteFigures>) -> Vec<Chip> {
    let mut chips = worded(asio_state_chips(state, f));
    let Some(d) = d else { return chips };
    let clock = if d.clock_ready {
        "hodiny Dante v poriadku"
    } else {
        "čaká na hodiny Dante"
    };
    chips.push(chip("dante-clock", clock.to_string(), CLOCK_TIP));
    if let Some(name) = d.other_name() {
        chips.push(chip(
            "dante-name",
            format!("v sieti ako „{name}“"),
            NAME_TIP,
        ));
    }
    chips.push(chip(
        "dante-flows",
        format!("prúdy {}", d.live_flows),
        FLOWS_TIP,
    ));
    chips.push(chip(
        "dante-late",
        format!(
            "paket neskoro max {} ms · odoslanie max {} ms",
            ms_sk(d.late_max_us),
            ms_sk(d.send_max_us)
        ),
        LATE_TIP,
    ));
    if d.tx_send_errors > 0 {
        chips.push(chip(
            "dante-lost",
            format!("stratené pakety {}", d.tx_send_errors),
            LOST_TIP,
        ));
    }
    if d.pump_late + d.pump_missed + d.pump_overruns > 0 {
        chips.push(chip(
            "dante-pump",
            format!(
                "bloky: neskoro {} · vynechané {} · nestihnuté {}",
                d.pump_late, d.pump_missed, d.pump_overruns
            ),
            PUMP_TIP,
        ));
    }
    chips
}

/// The conversion chip of a Dante output: the worker hands the device the
/// program's 48 kHz and dlink converts it to the entry's effective network
/// rate `network_hz` on the device's clock (#285 step 2), so the chip names
/// the network's rate, never the worker's (always the program's).
fn conversion(network_hz: u32) -> Chip {
    let program = khz_sk(PROGRAM_RATE);
    if network_hz == PROGRAM_RATE {
        let text = format!("{program} kHz bez prevodu");
        return chip("asio-conversion", text, NO_CONVERSION_TIP);
    }
    let text = format!(
        "{program} → {} kHz (prevádza zariadenie Dante)",
        khz_sk(network_hz)
    );
    chip("asio-conversion", text, CONVERSION_TIP)
}

/// The second line: the ASIO worker's resampling, in a Dante output's words,
/// its conversion chip naming the network rate `network_hz` the device
/// converts to.
pub fn dante_resampling_chips(f: &AsioFigures, network_hz: u32) -> Vec<Chip> {
    worded(asio_resampling_chips(f))
        .into_iter()
        .map(|c| match c.key {
            "asio-conversion" => conversion(network_hz),
            _ => c,
        })
        .collect()
}

/// The Slovak reason of a waiting Dante output, by the worker's stable code.
pub fn dante_reason_sk(code: &str) -> &'static str {
    match code {
        "refused" => "zariadenie Dante sa nedá spustiť — skontroluj názov a adresu IP",
        "failed" => "chyba zariadenia Dante",
        "reset" => "zariadenie Dante sa reštartuje",
        "rate_changed" => "zariadenie Dante zmenilo frekvenciu",
        "clock_lost" => "zariadenie Dante stratilo hodiny",
        "stalled" => "zariadenie Dante neodpovedá",
        "no_adapter" => "sieťový adaptér s týmto názvom v počítači nie je",
        "no_address" => {
            "sieťový adaptér Dante zatiaľ nemá adresu IP — výstup sa spustí sám, keď ju dostane"
        }
        "address_settling" => {
            "sieťový adaptér má inú adresu IP ako výstup — o pár sekúnd sa spustí na nej"
        }
        "many_addresses" => {
            "sieťový adaptér má viac adries IP — doplň tú, na ktorej má Dante bežať"
        }
        "address_changed" => "sieťový adaptér Dante dostal inú adresu IP — výstup sa spúšťa na nej",
        "held" => "predchádzajúci výstup ešte neuvoľnil zariadenie Dante",
        "parked" => "zariadenie Dante zamrzlo — pomôže len reštart MediaPlayera",
        "no_clock" => {
            "zariadenie Dante nemá hodiny — v sieti Dante nebežia hodiny PTP, alebo na tomto počítači chýba Npcap"
        }
        "clock_off_rate" => {
            "zariadenie Dante neberie zvuk svojou frekvenciou — hodiny sa nedajú použiť"
        }
        _ => "neznámy dôvod",
    }
}

/// The dashboard's line for a Dante output that is not running: as
/// `asio_waiting_text`, with no next try for a parked device.
pub fn dante_waiting_text(
    state: &str,
    reason_code: Option<&str>,
    retry_in_s: Option<f64>,
) -> String {
    let mut parts = vec![state.to_string()];
    if let Some(code) = reason_code {
        parts.push(dante_reason_sk(code).to_string());
    }
    if let Some(s) = retry_in_s
        && reason_code != Some("parked")
    {
        parts.push(format!("ďalší pokus o {s:.0} s"));
    }
    parts.join(" · ")
}

#[cfg(test)]
#[path = "dante_status_tests.rs"]
mod tests;
