//! Windows' Miracast receiver (`Windows.Media.Miracast`).
//!
//! It works from a plain desktop process. It needs Windows' optional feature
//! "Wireless Display" and a switched-on Wi-Fi card (no network, for the
//! radio's sake alone): with them it listens over the radio and on TCP 7250,
//! which is how a sender on the same LAN comes in (MS-MICE).
//!
//! The media source it creates offers no Media Foundation interface, but its
//! own address (`mcrecv://…`), opened in THIS process, is an ordinary
//! `IMFMediaSource`; [`crate::reader`] reads it.
//!
//! What happens goes to the standard output, a line each, which SongPlayer
//! logs: `state <word>[: <why>]`.

use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::time::Duration;

use windows::Foundation::TypedEventHandler;
use windows::Media::Miracast::{
    MiracastReceiver, MiracastReceiverApplySettingsStatus, MiracastReceiverAuthorizationMethod,
    MiracastReceiverConnection, MiracastReceiverConnectionCreatedEventArgs,
    MiracastReceiverDisconnectReason, MiracastReceiverDisconnectedEventArgs,
    MiracastReceiverListeningStatus, MiracastReceiverMediaSourceCreatedEventArgs,
    MiracastReceiverSession, MiracastReceiverSessionStartStatus,
};
use windows::Win32::Media::MediaFoundation::{
    IMFMediaSource, MF_OBJECT_TYPE, MF_RESOLUTION_MEDIASOURCE, MF_VERSION, MFCreateSourceResolver,
    MFSTARTUP_FULL, MFStartup,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::core::{HSTRING, Interface, Result as WinResult};

use crate::args::Args;
use crate::reader;

/// The sharer's name when the sender gives none.
const UNNAMED: &str = "Notebook / Android (Miracast)";
/// How often the receiver's own state is checked.
const CHECK: Duration = Duration::from_secs(1);

/// A media source to hand to the reading thread.
pub struct Source(pub IMFMediaSource);
// SAFETY: the `mcrecv` source is created and used in the multithreaded
// apartment every thread of this program joins; Media Foundation's sources
// are free-threaded there.
unsafe impl Send for Source {}

enum Event {
    /// The sender connected.
    Connected(MiracastReceiverConnection),
    /// Its stream can be read.
    Media(Source, MiracastReceiverConnection),
    /// Its stream could not be opened.
    Failed(String, MiracastReceiverConnection),
    Disconnected,
}

fn say(state: &str) {
    println!("state {state}");
}

/// Listen until the receiver stops working (the error says how); a cast is
/// served on a thread of its own.
pub fn run(args: &Args) -> Result<(), String> {
    // SAFETY: plain process-wide initialisation, before any other call.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED)
            .ok()
            .map_err(at("COM"))?;
        MFStartup(MF_VERSION, MFSTARTUP_FULL).map_err(at("Media Foundation"))?;
    }
    let receiver = MiracastReceiver::new().map_err(at("the receiver"))?;
    apply_settings(&receiver, &args.name)?;
    let (tx, rx) = channel();
    let session = listen(&receiver, tx)?;
    say("listening");
    let mut casting = false;
    let mut serving: Option<std::thread::JoinHandle<()>> = None;
    loop {
        match rx.recv_timeout(CHECK) {
            Ok(Event::Connected(c)) => {
                casting = true;
                say(&format!("connected: {}", name_of(&c)));
            }
            Ok(Event::Media(source, connection)) => {
                let (server, name) = (args.server.clone(), name_of(&connection));
                serving = Some(std::thread::spawn(move || {
                    if let Err(why) = reader::serve(source, name, &server) {
                        say(&format!("ended: {why}"));
                        let _ = connection.Disconnect(MiracastReceiverDisconnectReason::Finished);
                    }
                }));
                say("casting");
            }
            Ok(Event::Failed(why, connection)) => {
                say(&format!("ended: {why}"));
                let _ = connection.Disconnect(MiracastReceiverDisconnectReason::Finished);
            }
            Ok(Event::Disconnected) => {
                casting = false;
                if let Some(thread) = serving.take() {
                    let _ = thread.join();
                }
                say("listening");
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Err("the session is gone".into()),
        }
        let state = listening_state(&receiver).map_err(at("the receiver's state"))?;
        if !casting && state != MiracastReceiverListeningStatus::Listening {
            let _ = session.Close();
            return Err(format!("it does not listen any more ({})", word(state)));
        }
    }
}

/// The name shown to senders, and nothing to type on either side.
fn apply_settings(receiver: &MiracastReceiver, name: &str) -> Result<(), String> {
    let apply = || -> WinResult<MiracastReceiverApplySettingsStatus> {
        let s = receiver.GetDefaultSettings()?;
        s.SetFriendlyName(&HSTRING::from(name))?;
        s.SetAuthorizationMethod(MiracastReceiverAuthorizationMethod::None)?;
        s.SetRequireAuthorizationFromKnownTransmitters(false)?;
        receiver.DisconnectAllAndApplySettings(&s)?.Status()
    };
    match apply().map_err(at("the receiver's settings"))? {
        MiracastReceiverApplySettingsStatus::Success => Ok(()),
        other => Err(format!(
            "the receiver's settings were refused ({})",
            other.0
        )),
    }
}

fn listen(
    receiver: &MiracastReceiver,
    tx: Sender<Event>,
) -> Result<MiracastReceiverSession, String> {
    let session = receiver.CreateSession(None).map_err(at("the session"))?;
    let start = || -> WinResult<_> {
        // The first sender keeps the hall, as with the iPhone receiver.
        session.SetAllowConnectionTakeover(false)?;
        session.SetMaxSimultaneousConnections(1)?;
        let events = tx.clone();
        session.ConnectionCreated(&TypedEventHandler::new(
            move |_, a: &Option<MiracastReceiverConnectionCreatedEventArgs>| {
                if let Some(a) = a {
                    let _ = events.send(Event::Connected(a.Connection()?));
                }
                Ok(())
            },
        ))?;
        let events = tx.clone();
        session.MediaSourceCreated(&TypedEventHandler::new(
            move |_, a: &Option<MiracastReceiverMediaSourceCreatedEventArgs>| {
                let Some(a) = a else { return Ok(()) };
                let connection = a.Connection()?;
                let opened = a.MediaSource()?.Uri()?.RawUri().and_then(|u| open(&u));
                let _ = events.send(match opened {
                    Ok(s) => Event::Media(s, connection),
                    Err(e) => {
                        Event::Failed(format!("its stream could not be opened: {e}"), connection)
                    }
                });
                Ok(())
            },
        ))?;
        session.Disconnected(&TypedEventHandler::new(
            move |_, _: &Option<MiracastReceiverDisconnectedEventArgs>| {
                let _ = tx.send(Event::Disconnected);
                Ok(())
            },
        ))?;
        session.Start()
    };
    let started = start().map_err(at("the session"))?;
    match started.Status().map_err(at("the session"))? {
        MiracastReceiverSessionStartStatus::Success => Ok(session),
        MiracastReceiverSessionStartStatus::MiracastNotSupported => Err(
            "Miracast is not available: the Wi-Fi card is off or \"Wireless Display\" is not installed"
                .into(),
        ),
        other => Err(format!(
            "the session did not start ({}, {:?})",
            other.0,
            started.ExtendedError().map(|e| e.message())
        )),
    }
}

/// The receiver's stream by its own address (module doc).
fn open(address: &HSTRING) -> WinResult<Source> {
    // SAFETY: the out parameters are locals that live over the call.
    unsafe {
        let resolver = MFCreateSourceResolver()?;
        let (mut kind, mut object) = (MF_OBJECT_TYPE::default(), None);
        resolver.CreateObjectFromURL(
            address,
            MF_RESOLUTION_MEDIASOURCE.0 as u32,
            None,
            &mut kind,
            &mut object,
        )?;
        let object = object.ok_or_else(windows::core::Error::empty)?;
        Ok(Source(object.cast()?))
    }
}

fn listening_state(receiver: &MiracastReceiver) -> WinResult<MiracastReceiverListeningStatus> {
    receiver.GetStatus()?.ListeningStatus()
}

fn word(state: MiracastReceiverListeningStatus) -> &'static str {
    match state {
        MiracastReceiverListeningStatus::NotListening => "not listening",
        MiracastReceiverListeningStatus::Listening => "listening",
        MiracastReceiverListeningStatus::ConnectionPending => "a connection is pending",
        MiracastReceiverListeningStatus::Connected => "connected",
        MiracastReceiverListeningStatus::DisabledByPolicy => "disabled by a policy",
        MiracastReceiverListeningStatus::TemporarilyDisabled => "switched off for now",
        _ => "unknown",
    }
}

fn name_of(connection: &MiracastReceiverConnection) -> String {
    connection
        .Transmitter()
        .and_then(|t| t.Name())
        .map(|n| n.to_string())
        .ok()
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| UNNAMED.to_string())
}

fn at(what: &'static str) -> impl Fn(windows::core::Error) -> String {
    move |e| format!("{what}: {e}")
}
