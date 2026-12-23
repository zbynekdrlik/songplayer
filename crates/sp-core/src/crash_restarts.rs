//! #414: how MediaPlayer's last unplanned ends went, as the keeper
//! (`crates/sp-keeper`) writes them, the server answers them
//! (`GET /api/v1/crash-restarts`) and the health bar says them.

use serde::{Deserialize, Serialize};

use crate::audio_faults::ago_sk;
use crate::health::HealthTone;

/// The waits before a restart, seconds: the first crash in a row waits the
/// first one. A crash after the last one is not followed by a restart.
pub const WAITS_S: [u32; 5] = [2, 5, 15, 60, 300];

/// An app that ran this long ended its row of crashes.
pub const SETTLED_S: u64 = 600;

/// How far back the server answers and the health bar counts: 24 hours.
pub const SHOWN_MS: i64 = 86_400_000;

/// One unplanned end of the app.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrashEnd {
    /// When it ended, UTC ms.
    pub at_ms: i64,
    /// The process's exit code; `None` when it could not be read.
    pub exit_code: Option<u32>,
    /// How long it had run, seconds.
    pub ran_s: u64,
    /// Its place in the row of crashes, from 1.
    pub streak: u32,
    /// The wait before the app is started again; `None` = it is not.
    pub restart_in_s: Option<u32>,
}

/// `GET /api/v1/crash-restarts`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrashRestarts {
    /// Whether the keeper watches this process; `None` off Windows.
    pub kept: Option<bool>,
    /// The ends of the last [`SHOWN_MS`], oldest first.
    pub ends: Vec<CrashEnd>,
    /// The server's clock, UTC ms.
    pub now_ms: i64,
    /// Why `ends` may lack a crash: the record cannot be read, or the keeper
    /// could not write one of this app's crashes to it.
    pub error: Option<String>,
}

/// An exit code as Windows people write it: `3`, `0xC0000005`.
pub fn code_text(code: u32) -> String {
    if code < 0x1_0000 {
        code.to_string()
    } else {
        format!("0x{code:08X}")
    }
}

/// The health bar's segment: tone, text, tooltip. Nothing while the keeper
/// watches, the app did not crash in the last day and the record tells so.
pub fn label(status: &CrashRestarts) -> Option<(HealthTone, String, String)> {
    let known = known_label(status);
    let Some(error) = &status.error else {
        return known;
    };
    let missing = format!("{NOT_COMPLETE}, niektorý pád v ňom môže chýbať ({error}).");
    Some(match known {
        Some((tone, text, tip)) => (tone, text, format!("{tip} {missing}")),
        None => (HealthTone::Warn, NOT_COMPLETE.to_string(), missing),
    })
}

/// What the record says, whether it is complete or not.
fn known_label(status: &CrashRestarts) -> Option<(HealthTone, String, String)> {
    let Some(last) = status.ends.last() else {
        return (status.kept == Some(false)).then(|| {
            (
                HealthTone::Warn,
                "Po páde sa nespustí".to_string(),
                format!("Aplikácia beží bez dozoru: {NOT_KEPT}"),
            )
        });
    };
    let ago_ms = status.now_ms - last.at_ms;
    let code = last.exit_code.map_or("neznámy kód".to_string(), |c| {
        format!("kód {}", code_text(c))
    });
    let text = match status.ends.len() {
        1 => format!("Aplikácia spadla {}", ago_sk(ago_ms)),
        n => format!("Aplikácia spadla {n}× za 24 h"),
    };
    let mut tip = format!("Naposledy spadla {} ({code}).", ago_sk(ago_ms));
    // The row ends once the app, back after its wait, has run long enough.
    let settled_s = SETTLED_S as i64 + last.restart_in_s.map_or(0, i64::from);
    let in_a_row = ago_ms < settled_s * 1000;
    let last_try = last.streak as usize == WAITS_S.len();
    let tone = if status.kept == Some(false) {
        tip.push_str(&format!(" {NOT_KEPT}"));
        HealthTone::Error
    } else if last.restart_in_s.is_none() {
        tip.push_str(" Padala stále dookola, preto sa už sama nespustila.");
        HealthTone::Error
    } else if in_a_row && last_try {
        tip.push_str(" Spustila sa sama, ale ak teraz spadne znova, už sa nespustí.");
        HealthTone::Error
    } else {
        tip.push_str(" Spustila sa znova sama.");
        HealthTone::Warn
    };
    Some((tone, text, tip))
}

const NOT_COMPLETE: &str = "Záznam o pádoch nie je úplný";
const NOT_KEPT: &str = "Ak teraz spadne, sama sa nespustí. Pomôže reštart aplikácie.";

#[cfg(test)]
#[path = "crash_restarts_tests.rs"]
mod tests;
