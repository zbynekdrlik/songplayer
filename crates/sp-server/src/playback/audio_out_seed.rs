//! #289 step 4: the stored outputs move, once, from "delay added to a hidden
//! part" to "delay from the stamp", every output sounding at the same instant
//! before and after.
//!
//! **VBAN** hid two slots and a converter padded to 16.7 ms (off 48 kHz), or
//! 15 ms and the converter's own delay with `audio_low_latency` on: both are
//! known here, so [`seeded`] writes the sum. **ASIO / Dante** hid two slots,
//! the resampler and the device's own latency, which only an open device
//! tells (PP is off, a driver may be missing for weeks). Such an entry gets
//! the flag `hand_off_delay` and plays exactly as before; once its output ran,
//! it knows the figure (`asio_out_delay.rs`) and [`settle`] writes it, for an
//! enabled entry minutes and for a disabled one months later.
//!
//! **Once.** [`seed_outputs`] is one transaction: the list, the marker
//! ([`SETTING_AUDIO_DELAY_MODEL`]), a copy of the old list and the end of
//! `audio_low_latency`. A crash leaves all of it or none; with the marker
//! there nothing is converted again, so an output added later keeps the
//! number it was given. Until the marker is written (a database that refuses
//! the write) [`present`] converts what is read, so no output plays at
//! another instant meanwhile.
//!
//! **Rollback.** An older version skips an entry whose delay has a fraction:
//! put the value of [`SETTING_AUDIO_OUTPUTS_BEFORE_STAMP`] back into
//! `audio_outputs` and delete the marker first.

use std::collections::BTreeMap;

use serde_json::value::RawValue;
use sp_core::audio_delay::{
    DELAY_MODEL_STAMP, LEGACY_LOW_LATENCY_KEY, SETTING_AUDIO_DELAY_MODEL,
    SETTING_AUDIO_OUTPUTS_BEFORE_STAMP, in_range,
};
use sp_core::audio_outputs::{OutputEntry, OutputType, PROGRAM_RATE, RateChoice, effective_rate};
use sp_core::config::{SETTING_AUDIO_NETWORK_RATE, SETTING_AUDIO_OUTPUTS, audio_network_rate};
use sqlx::{Sqlite, SqlitePool, Transaction};

use crate::playback::asio_out::round_ms;
use crate::playback::audio_out_config::parse_stored;
use crate::playback::vban_rate::conversion_delay_frames;

/// What a VBAN output hid until step 4, ms: two grid slots.
const SLOTS_MS: f64 = 66.6666;
/// The converter's padded delay off 48 kHz, ms (`rate / 60` frames).
const PADDED_MS: f64 = 1_000.0 / 60.0;
/// The two slots' stand-in with `audio_low_latency` on, ms.
const LOW_LATENCY_MS: f64 = 15.0;

type Fields = BTreeMap<String, Box<RawValue>>;

/// What a VBAN output at `rate_hz` added to its entry's delay, ms.
pub fn vban_hidden_ms(rate_hz: u32, low_latency: bool) -> f64 {
    if low_latency {
        LOW_LATENCY_MS + conversion_delay_frames(rate_hz) as f64 * 1_000.0 / f64::from(rate_hz)
    } else if rate_hz == PROGRAM_RATE {
        SLOTS_MS
    } else {
        SLOTS_MS + PADDED_MS
    }
}

fn read<T: serde::de::DeserializeOwned>(fields: &Fields, key: &str) -> Option<T> {
    serde_json::from_str(fields.get(key)?.get()).ok()
}

fn put(fields: &mut Fields, key: &str, value: &impl serde::Serialize) -> Option<()> {
    let raw = serde_json::value::to_raw_value(value).ok()?;
    fields.insert(key.to_string(), raw);
    Some(())
}

/// One entry moved over; `None` for one this version cannot read (it is
/// skipped and named as before, and stays as it is).
fn seeded_entry(item: &RawValue, network_rate: u32, low_latency: bool) -> Option<Box<RawValue>> {
    let mut fields: Fields = serde_json::from_str(item.get()).ok()?;
    let kind = OutputType::parse(&read::<String>(&fields, "type")?)?;
    let delay_ms: f64 = match fields.contains_key("delay_ms") {
        true => read(&fields, "delay_ms")?,
        false => 0.0,
    };
    let rate = match fields.contains_key("rate") {
        true => read(&fields, "rate")?,
        false => RateChoice::Network,
    };
    match kind {
        OutputType::Vban => {
            let hidden = vban_hidden_ms(effective_rate(rate, network_rate), low_latency);
            put_delay(&mut fields, round_ms(delay_ms + hidden))?;
        }
        OutputType::Asio | OutputType::Dante => {
            put_delay(&mut fields, delay_ms)?;
            put(&mut fields, "hand_off_delay", &true)?;
        }
    }
    serde_json::value::to_raw_value(&fields).ok()
}

/// A whole delay is written as an integer, as `OutputEntry` writes it.
fn put_delay(fields: &mut Fields, ms: f64) -> Option<()> {
    if ms.fract() == 0.0 {
        put(fields, "delay_ms", &(ms as i64))
    } else {
        put(fields, "delay_ms", &ms)
    }
}

/// The stored list `raw` counted from the stamp (pure); a value that is no
/// list stays as it is.
pub fn seeded(raw: &str, network_rate: u32, low_latency: bool) -> String {
    let Ok(items) = serde_json::from_str::<Vec<Box<RawValue>>>(raw) else {
        return raw.to_string();
    };
    let moved: Vec<Box<RawValue>> = items
        .into_iter()
        .map(|item| seeded_entry(&item, network_rate, low_latency).unwrap_or(item))
        .collect();
    serde_json::to_string(&moved).unwrap_or_else(|_| raw.to_string())
}

/// The settings the move reads.
#[derive(Debug, Default)]
struct Rows(Vec<(String, String)>);

impl Rows {
    async fn read<'e>(db: impl sqlx::Executor<'e, Database = Sqlite>) -> Result<Self, sqlx::Error> {
        sqlx::query_as("SELECT key, value FROM settings WHERE key IN (?, ?, ?, ?)")
            .bind(SETTING_AUDIO_DELAY_MODEL)
            .bind(SETTING_AUDIO_OUTPUTS)
            .bind(SETTING_AUDIO_NETWORK_RATE)
            .bind(LEGACY_LOW_LATENCY_KEY)
            .fetch_all(db)
            .await
            .map(Self)
    }

    fn get(&self, key: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    /// The move has run.
    fn done(&self) -> bool {
        self.get(SETTING_AUDIO_DELAY_MODEL).is_some()
    }

    fn network_rate(&self) -> u32 {
        audio_network_rate(self.get(SETTING_AUDIO_NETWORK_RATE))
    }

    /// The list, counted from the stamp whether the move has run or not.
    fn list(&self) -> Option<String> {
        let raw = self.get(SETTING_AUDIO_OUTPUTS)?;
        if self.done() {
            return Some(raw.to_string());
        }
        let low = self
            .get(LEGACY_LOW_LATENCY_KEY)
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"));
        Some(seeded(raw, self.network_rate(), low))
    }
}

/// The stored list and the network rate as the outputs task runs them.
pub async fn present(pool: &SqlitePool) -> Result<(Option<String>, u32), sqlx::Error> {
    let rows = Rows::read(pool).await?;
    Ok((rows.list(), rows.network_rate()))
}

async fn store(
    tx: &mut Transaction<'_, Sqlite>,
    key: &str,
    value: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query("INSERT OR REPLACE INTO settings (key, value) VALUES (?, ?)")
        .bind(key)
        .bind(value)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// The move (see the module doc); the outputs task runs it at its start.
/// `Some((before, after))` when it moved a list now.
pub async fn seed_outputs(pool: &SqlitePool) -> Result<Option<(String, String)>, sqlx::Error> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let rows = Rows::read(&mut *tx).await?;
    if rows.done() {
        return Ok(None);
    }
    let before = rows.get(SETTING_AUDIO_OUTPUTS).map(str::to_string);
    let moved = before.zip(rows.list());
    if let Some((before, after)) = &moved {
        store(&mut tx, SETTING_AUDIO_OUTPUTS_BEFORE_STAMP, before).await?;
        store(&mut tx, SETTING_AUDIO_OUTPUTS, after).await?;
    }
    store(&mut tx, SETTING_AUDIO_DELAY_MODEL, DELAY_MODEL_STAMP).await?;
    sqlx::query("DELETE FROM settings WHERE key = ?")
        .bind(LEGACY_LOW_LATENCY_KEY)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(moved)
}

/// The list `raw` with `entry`'s delay counted from the stamp (`stamp_ms`):
/// `None` when it holds no such entry any more (edited, removed, already
/// written) or the figure is none an entry may have.
pub fn settled(raw: &str, entry: &OutputEntry, stamp_ms: f64) -> Option<String> {
    if !entry.hand_off_delay || !in_range(stamp_ms) {
        return None;
    }
    let stored = parse_stored(Some(raw)).entries;
    let same = |e: &OutputEntry| crate::playback::audio_out_task::same_but_name_or_gain(e, entry);
    if !stored.iter().any(same) {
        return None;
    }
    let mut items: Vec<Box<RawValue>> = serde_json::from_str(raw).ok()?;
    for item in &mut items {
        let Ok(mut fields) = serde_json::from_str::<Fields>(item.get()) else {
            continue;
        };
        if read::<String>(&fields, "id").as_deref() == Some(entry.id.as_str()) {
            fields.remove("hand_off_delay");
            put_delay(&mut fields, stamp_ms)?;
            *item = serde_json::value::to_raw_value(&fields).ok()?;
        }
    }
    serde_json::to_string(&items).ok()
}

/// Write `entry`'s settled delay into the stored list; whether it was. A list
/// saved in between wins: the next pass tries again.
pub async fn settle(
    pool: &SqlitePool,
    entry: &OutputEntry,
    stamp_ms: f64,
) -> Result<bool, sqlx::Error> {
    let rows = Rows::read(pool).await?;
    let Some(raw) = rows.get(SETTING_AUDIO_OUTPUTS).filter(|_| rows.done()) else {
        return Ok(false);
    };
    let Some(text) = settled(raw, entry, stamp_ms) else {
        return Ok(false);
    };
    let done = sqlx::query("UPDATE settings SET value = ? WHERE key = ? AND value = ?")
        .bind(text)
        .bind(SETTING_AUDIO_OUTPUTS)
        .bind(raw)
        .execute(pool)
        .await?;
    Ok(done.rows_affected() > 0)
}

#[cfg(test)]
#[path = "audio_out_seed_tests.rs"]
mod tests;
