//! One phone's RTSP dialogue (RFC 2326, the publishing half): a request in,
//! an answer and what it means out. No socket and no clock but the caller's.
//!
//! - **The PIN** is the password of HTTP's Basic scheme; the user name is
//!   not looked at. The whole dialogue needs it, OPTIONS too (the phone's app
//!   asks for its password there first). [`PinGuards`] slow guessing down
//!   over all connections of one address: four digits are quickly tried
//!   otherwise. Another phone's right PIN counts meanwhile.
//! - **TCP only:** a SETUP is answered with its interleaved channels, and one
//!   that offers UDP alone is refused (461). The hall's Wi-Fi loses packets,
//!   and the share holds its sound back 400 ms anyway.
//! - **The keeping alive:** the answers name a timeout of
//!   [`SESSION_TIMEOUT_S`], and ScreenStream then sends GET_PARAMETER 5 s
//!   before it is over.

use std::collections::HashMap;
use std::net::IpAddr;

use base64::Engine as _;
use rtsp_types::headers::{
    AUTHORIZATION, CSEQ, HeaderName, PUBLIC, SESSION, TRANSPORT, WWW_AUTHENTICATE,
};
use rtsp_types::{Method, Request, Response, StatusCode, Version};

use super::offer::{self, Offer};

/// The silence the answers allow a phone, s.
pub const SESSION_TIMEOUT_S: u32 = 15;
/// Wrong PINs in a row before every try is refused for a while.
pub const WRONG_PINS: u32 = 10;
/// How long that while is, µs.
pub const LOCKED_US: i64 = 60_000_000;

/// Addresses kept before the ones that are not locked are forgotten.
pub const GUARDED: usize = 64;

/// A guard for each address that gave a wrong PIN.
#[derive(Debug, Default)]
pub struct PinGuards(HashMap<IpAddr, PinGuard>);

impl PinGuards {
    /// The guard of `from`, at `now_us`.
    pub fn of(&mut self, from: IpAddr, now_us: i64) -> &mut PinGuard {
        if self.0.len() >= GUARDED && !self.0.contains_key(&from) {
            self.0.retain(|_, g| g.locked(now_us));
        }
        self.0.entry(from).or_default()
    }
}

/// The wrong PINs of one address, all its connections together.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PinGuard {
    wrong: u32,
    locked_until: Option<i64>,
}

impl PinGuard {
    fn locked(&self, now_us: i64) -> bool {
        self.locked_until.is_some_and(|t| now_us < t)
    }

    /// Whether `given` is the `pin`, asked at `now_us`. While the guard is
    /// locked nothing is.
    fn admits(&mut self, given: &str, pin: &str, now_us: i64) -> bool {
        if self.locked(now_us) {
            return false;
        }
        if given == pin {
            *self = Self::default();
            return true;
        }
        self.wrong += 1;
        if self.wrong >= WRONG_PINS {
            self.wrong = 0;
            self.locked_until = Some(now_us + LOCKED_US);
        }
        false
    }
}

/// What the connection does after the answer is sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Then {
    GoOn,
    /// Nothing more is read: a wrong PIN, or the phone's goodbye.
    Close,
}

/// The interleaved channels of the streams' RTP.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Channels {
    pub video: Option<u8>,
    pub audio: Option<u8>,
}

/// See the module doc.
pub struct Dialogue {
    pin: String,
    session: String,
    admitted: bool,
    offer: Option<Offer>,
    channels: Channels,
    recording: bool,
}

type Answer = (Response<Vec<u8>>, Then);

impl Dialogue {
    /// `session`: this connection's own identifier.
    pub fn new(pin: String, session: String) -> Self {
        Self {
            pin,
            session,
            admitted: false,
            offer: None,
            channels: Channels::default(),
            recording: false,
        }
    }

    /// The right PIN was given.
    pub fn admitted(&self) -> bool {
        self.admitted
    }

    /// The streams' channels once the phone records.
    pub fn recording(&self) -> Option<Channels> {
        self.recording.then_some(self.channels)
    }

    /// The answer to `r`, asked at `now_us`. `begin` starts the share's
    /// session, `false` while another sharer is on it.
    pub fn answer(
        &mut self,
        r: &Request<Vec<u8>>,
        guard: &mut PinGuard,
        now_us: i64,
        begin: impl FnOnce() -> bool,
    ) -> Answer {
        if !self.admitted {
            match password(r) {
                Some(given) if guard.admits(&given, &self.pin, now_us) => self.admitted = true,
                given => {
                    let mut answer = self.plain(r, StatusCode::Unauthorized);
                    answer.append_header(WWW_AUTHENTICATE, "Basic realm=\"SongPlayer\"");
                    let then = match given {
                        Some(_) => Then::Close,
                        None => Then::GoOn,
                    };
                    return (answer, then);
                }
            }
        }
        let answer = match r.method() {
            Method::Options => {
                let mut a = self.plain(r, StatusCode::Ok);
                a.append_header(
                    PUBLIC,
                    "OPTIONS, ANNOUNCE, SETUP, RECORD, GET_PARAMETER, TEARDOWN",
                );
                a
            }
            Method::GetParameter => self.plain(r, StatusCode::Ok),
            Method::Announce => self.announce(r),
            Method::Setup => self.setup(r),
            Method::Record => self.record(r, begin),
            Method::Teardown => return (self.plain(r, StatusCode::Ok), Then::Close),
            _ => self.plain(r, StatusCode::MethodNotAllowed),
        };
        (answer, Then::GoOn)
    }

    fn announce(&mut self, r: &Request<Vec<u8>>) -> Response<Vec<u8>> {
        if self.recording {
            return self.plain(r, StatusCode::MethodNotValidInThisState);
        }
        self.channels = Channels::default();
        match offer::read(r.body()) {
            Ok(offer) => {
                self.offer = Some(offer);
                self.plain(r, StatusCode::Ok)
            }
            Err(why) => {
                self.offer = None;
                self.said(r, StatusCode::UnsupportedMediaType, why.text())
            }
        }
    }

    fn setup(&mut self, r: &Request<Vec<u8>>) -> Response<Vec<u8>> {
        let Some(offer) = self.offer.as_ref().filter(|_| !self.recording) else {
            return self.plain(r, StatusCode::MethodNotValidInThisState);
        };
        let uri = r.request_uri().map(|u| u.as_str()).unwrap_or_default();
        let names = |control: &str| {
            uri.strip_suffix(control)
                .is_some_and(|before| before.is_empty() || before.ends_with('/'))
        };
        let is_video = names(&offer.video.control);
        if !is_video && !offer.audio.as_ref().is_some_and(|a| names(&a.control)) {
            return self.plain(r, StatusCode::NotFound);
        }
        let asked = header(r, &TRANSPORT).unwrap_or_default();
        let Some(rtp) = interleaved(asked, if is_video { 0 } else { 2 }) else {
            return self.plain(r, StatusCode::UnsupportedTransport);
        };
        let slot = if is_video {
            &mut self.channels.video
        } else {
            &mut self.channels.audio
        };
        *slot = Some(rtp);
        let mut a = self.plain(r, StatusCode::Ok);
        a.append_header(
            TRANSPORT,
            format!(
                "RTP/AVP/TCP;unicast;interleaved={rtp}-{};mode=record",
                rtp + 1
            ),
        );
        a
    }

    fn record(&mut self, r: &Request<Vec<u8>>, begin: impl FnOnce() -> bool) -> Response<Vec<u8>> {
        if self.channels.video.is_none() || self.recording {
            return self.plain(r, StatusCode::MethodNotValidInThisState);
        }
        if !begin() {
            return self.said(
                r,
                StatusCode::ServiceUnavailable,
                "Somebody else is sharing now",
            );
        }
        self.recording = true;
        self.plain(r, StatusCode::Ok)
    }

    fn plain(&self, r: &Request<Vec<u8>>, status: StatusCode) -> Response<Vec<u8>> {
        self.said(r, status, &status.to_string())
    }

    /// An answer whose first line says `text`.
    fn said(&self, r: &Request<Vec<u8>>, status: StatusCode, text: &str) -> Response<Vec<u8>> {
        let mut a = Response::builder(Version::V1_0, status)
            .reason_phrase(text)
            .build(Vec::new());
        if let Some(n) = header(r, &CSEQ) {
            a.append_header(CSEQ, n);
        }
        if self.offer.is_some() {
            a.append_header(
                SESSION,
                format!("{};timeout={SESSION_TIMEOUT_S}", self.session),
            );
        }
        a
    }
}

fn header<'a>(r: &'a Request<Vec<u8>>, name: &HeaderName) -> Option<&'a str> {
    r.header(name).map(|v| v.as_str())
}

/// The password of a Basic `Authorization`.
fn password(r: &Request<Vec<u8>>) -> Option<String> {
    let (scheme, code) = header(r, &AUTHORIZATION)?.trim().split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("Basic") {
        return None;
    }
    let plain = base64::engine::general_purpose::STANDARD
        .decode(code.trim())
        .ok()?;
    let plain = String::from_utf8(plain).ok()?;
    Some(plain.split_once(':')?.1.to_string())
}

/// The RTP channel of the first interleaved transport asked for (`own` when
/// it names none). An odd one is refused: RTCP goes on the next.
fn interleaved(asked: &str, own: u8) -> Option<u8> {
    let tcp = asked
        .split(',')
        .map(str::trim)
        .find(|t| t.to_ascii_uppercase().starts_with("RTP/AVP/TCP"))?;
    let named = tcp
        .split(';')
        .find_map(|p| p.trim().strip_prefix("interleaved="));
    let Some(named) = named else {
        return Some(own);
    };
    let first = named.split('-').next()?.parse::<u8>().ok()?;
    first.is_multiple_of(2).then_some(first)
}

#[cfg(test)]
#[path = "dialogue_tests.rs"]
mod tests;
