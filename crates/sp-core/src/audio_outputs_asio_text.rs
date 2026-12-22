//! The dashboard's texts and choices for an ASIO output: its 1-based channels,
//! its driver list, why it waits. Re-exported by [`super`].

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
