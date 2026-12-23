//! #404: this node's own HTTPS on :443 — the two settings, their checks,
//! what `GET /api/v1/status` `web_tls` carries and the Slovak texts of
//! Nastavenia. The listener and the Let's Encrypt client are sp-server's
//! (`web_tls/`).
//!
//! - `web_tls_name`: the node's one public name (`spsnv.example.org`). Blank =
//!   off: nothing listens on 443.
//! - `acme_cf_token`: the Cloudflare API token (Zone > DNS > Edit on the
//!   name's zone) the certificate's DNS-01 records are written with. A
//!   secret setting (`config::SECRET_SETTINGS`).

use serde::{Deserialize, Serialize};

use crate::audio_faults::{LocalTime, dm_hm_sk, dm_sk};
use crate::config::SECRET_MASK;

/// The setting holding the node's public name.
pub const SETTING_WEB_TLS_NAME: &str = "web_tls_name";
/// The setting holding the Cloudflare API token (secret).
pub const SETTING_ACME_CF_TOKEN: &str = "acme_cf_token";

/// The port the node's HTTPS listens on.
pub const HTTPS_PORT: u16 = 443;

/// The longest DNS name.
const MAX_NAME_LEN: usize = 253;
/// The longest label of a DNS name.
const MAX_LABEL_LEN: usize = 63;
/// The fewest labels of a host under a zone (`host.example.org`): the zone
/// itself (`example.org`) is no host of this node.
const MIN_LABELS: usize = 3;
/// A Cloudflare token's length (they are 40 to about 60 characters).
const TOKEN_LEN: std::ops::RangeInclusive<usize> = 20..=256;

fn valid_label(label: &str) -> bool {
    (1..=MAX_LABEL_LEN).contains(&label.len())
        && !label.starts_with('-')
        && !label.ends_with('-')
        && label
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Whether `name` is one lower-case host name under a zone: no scheme, port,
/// path, wildcard or trailing dot, and no IP address (its last label has a
/// letter). It also names the certificate's folder, so nothing else may pass.
pub fn valid_name(name: &str) -> bool {
    let labels: Vec<&str> = name.split('.').collect();
    name.len() <= MAX_NAME_LEN
        && labels.len() >= MIN_LABELS
        && labels.iter().all(|label| valid_label(label))
        && labels
            .last()
            .is_some_and(|last| last.bytes().any(|b| b.is_ascii_lowercase()))
}

/// Whether `token` looks like a Cloudflare API token: 20 to 256 letters,
/// digits, `_` or `-`.
pub fn valid_token(token: &str) -> bool {
    TOKEN_LEN.contains(&token.len())
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// The name the node serves: the stored one, `None` when it is unset, blank
/// or no valid name (a row written past the checked PATCH).
pub fn configured_name(stored: Option<&str>) -> Option<String> {
    stored
        .map(str::trim)
        .filter(|name| valid_name(name))
        .map(str::to_string)
}

/// The token the certificate is asked with, `None` when it is unset, blank or
/// no token.
pub fn configured_token(stored: Option<&str>) -> Option<String> {
    stored
        .map(str::trim)
        .filter(|token| valid_token(token))
        .map(str::to_string)
}

/// The settings PATCH check of the two keys, stored trimmed; every other key
/// passes unchanged. A refusal never holds the value.
pub fn checked(key: &str, value: &str) -> Result<String, String> {
    let v = value.trim();
    match key {
        SETTING_WEB_TLS_NAME if v.is_empty() || valid_name(v) => Ok(v.to_string()),
        SETTING_WEB_TLS_NAME => Err(format!(
            "{SETTING_WEB_TLS_NAME} must be one lower-case host name under a zone (host.example.org), without a scheme, port, path or wildcard"
        )),
        SETTING_ACME_CF_TOKEN if v.is_empty() || valid_token(v) => Ok(v.to_string()),
        SETTING_ACME_CF_TOKEN => Err(format!(
            "{SETTING_ACME_CF_TOKEN} must be 20 to 256 letters, digits, _ or -"
        )),
        _ => Ok(value.to_string()),
    }
}

/// What the node's HTTPS does.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WebTlsState {
    /// No name is set: nothing listens on 443.
    #[default]
    Off,
    /// No certificate, and no Cloudflare token to get one with.
    NoToken,
    /// Not serving yet: no certificate, or port 443 is not open.
    Waiting,
    /// It serves the certificate.
    Serving,
    /// It serves the old certificate; its renewal failed.
    ServingRenewalFailed,
}

/// `web_tls` on `GET /api/v1/status`. Both instants are Unix seconds.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebTlsStatus {
    /// The name served (`null` while off).
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub state: WebTlsState,
    /// Whether port 443 is open.
    #[serde(default)]
    pub listening: bool,
    /// The end of the served certificate's validity.
    #[serde(default)]
    pub not_after: Option<i64>,
    /// Why it does not serve, why the renewal failed, or why the served
    /// certificate is not stored. Never a secret.
    #[serde(default)]
    pub last_error: Option<String>,
    /// When the certificate is asked for again after a failure.
    #[serde(default)]
    pub next_attempt: Option<i64>,
}

/// The https address of `path` (`/zdielat`) on the node's name.
pub fn https_url(name: &str, path: &str) -> String {
    format!("https://{name}{path}")
}

/// What the Nastavenia line shows before the status answered.
pub const LINE_LOADING_SK: &str = "HTTPS: načítavam…";
/// What it shows when the status cannot be read.
pub const LINE_UNAVAILABLE_SK: &str = "HTTPS: stav je nedostupný";

/// Nastavenia's state line. `now` is the browser's clock (Unix seconds);
/// `not_after` / `next_attempt` the status's two instants in its local time.
pub fn line_sk(
    status: &WebTlsStatus,
    now: i64,
    not_after: Option<LocalTime>,
    next_attempt: Option<LocalTime>,
) -> String {
    let name = status.name.as_deref().unwrap_or("?");
    let address = https_url(name, "");
    let retry = next_attempt
        .map(|t| format!(", ďalší pokus {}", dm_hm_sk(t)))
        .unwrap_or_default();
    let until = not_after
        .map(|t| {
            let verb = if status.not_after.is_some_and(|end| end <= now) {
                "vypršal"
            } else {
                "platí do"
            };
            format!("certifikát {verb} {}", dm_sk(t))
        })
        .unwrap_or_else(|| "certifikát".to_string());
    match status.state {
        WebTlsState::Off => "HTTPS: vypnuté — názov nie je nastavený".to_string(),
        WebTlsState::NoToken => {
            format!("HTTPS: {address} čaká — chýba token Cloudflare pre certifikát")
        }
        WebTlsState::Waiting if !status.listening && status.last_error.is_some() => {
            format!("HTTPS: {address} nebeží — port 443 sa nedá otvoriť, skúša sa každú minútu")
        }
        WebTlsState::Waiting if status.last_error.is_some() => {
            format!("HTTPS: {address} čaká — certifikát sa nepodarilo získať{retry}")
        }
        WebTlsState::Waiting => format!("HTTPS: {address} čaká — získava sa certifikát…"),
        // Served with an error: the certificate is not stored (yet).
        WebTlsState::Serving if status.last_error.is_some() => {
            format!("HTTPS: {address} beží, {until}, ale nepodarilo sa ho uložiť na disk")
        }
        WebTlsState::Serving => format!("HTTPS: {address} beží, {until}"),
        WebTlsState::ServingRenewalFailed => {
            format!("HTTPS: {address} beží, {until}, ale obnova zlyhala{retry}")
        }
    }
}

/// The section's title in Nastavenia.
pub const TITLE_SK: &str = "HTTPS adresa tohto uzla";
/// The name field's label.
pub const NAME_LABEL_SK: &str = "Verejný názov";
/// Its hint.
pub const NAME_TOOLTIP_SK: &str = "Jeden názov v doméne, napr. spsnv.newlevel.media — bez https://, portu a cesty. Prázdne = HTTPS je vypnuté; http://…:8920 funguje vždy.";
/// The token field's label.
pub const TOKEN_LABEL_SK: &str = "Token Cloudflare pre certifikát";
/// Its hint.
pub const TOKEN_TOOLTIP_SK: &str =
    "Token s právom Zone > DNS > Edit na doméne názvu; overuje sa ním certifikát Let's Encrypt.";
/// The Slovak refusal of a name the server would refuse.
pub const NAME_REFUSAL_SK: &str = "Verejný názov musí byť jeden názov malými písmenami, napr. spsnv.newlevel.media — bez https://, portu a cesty";
/// The Slovak refusal of a token the server would refuse.
pub const TOKEN_REFUSAL_SK: &str =
    "Token Cloudflare má 20 až 256 znakov: písmená, číslice, _ alebo -";

/// Why the typed name cannot be saved (`None`: it can; blank switches HTTPS
/// off).
pub fn name_refusal(typed: &str) -> Option<&'static str> {
    checked(SETTING_WEB_TLS_NAME, typed)
        .err()
        .map(|_| NAME_REFUSAL_SK)
}

/// Why the typed token cannot be saved (`None`: it can; the mask keeps the
/// stored one, blank clears it).
pub fn token_refusal(typed: &str) -> Option<&'static str> {
    if typed == SECRET_MASK {
        return None;
    }
    checked(SETTING_ACME_CF_TOKEN, typed)
        .err()
        .map(|_| TOKEN_REFUSAL_SK)
}

/// What a Nastavenia save sends for one of the two fields: the typed value
/// only when it differs from what the page loaded (#229: a tab opened before
/// it changed elsewhere never sends the old value back; the token's field
/// holds the mask).
pub fn to_send(loaded: Option<&str>, typed: &str) -> Option<String> {
    let typed = typed.trim();
    (typed != loaded.unwrap_or("").trim()).then(|| typed.to_string())
}

#[cfg(test)]
#[path = "web_tls_tests.rs"]
mod tests;
