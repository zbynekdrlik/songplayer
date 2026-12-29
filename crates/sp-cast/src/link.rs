//! The WebSocket to SongPlayer (`/api/v1/share/ws`), used by one thread.
//!
//! The server answers its status every second. Those answers are read off
//! between two sends ([`Link::poll`]), so the socket's receive buffer never
//! fills up, and the server's close (another one shares already) is seen.

use std::io::ErrorKind;
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use tungstenite::protocol::WebSocketConfig;
use tungstenite::{Error, Message, WebSocket};

use crate::wire::{Out, heartbeat};

/// How long the connect and each send may take.
const WAIT: Duration = Duration::from_secs(5);
/// A sign of life after this long with nothing sent.
const HEARTBEAT: Duration = Duration::from_secs(2);

pub struct Link {
    ws: WebSocket<TcpStream>,
    /// When something was sent last (`None`: nothing yet; the server wants
    /// the hello first, so there is no sign of life before it).
    sent: Option<Instant>,
}

impl Link {
    /// Connect to SongPlayer's `host:port`.
    pub fn open(server: &str) -> Result<Self, String> {
        let fail = |e: &dyn std::fmt::Display| format!("{server}: {e}");
        let addr = server
            .to_socket_addrs()
            .map_err(|e| fail(&e))?
            .next()
            .ok_or_else(|| fail(&"no address"))?;
        let stream = TcpStream::connect_timeout(&addr, WAIT).map_err(|e| fail(&e))?;
        let set = |s: &TcpStream| {
            s.set_nodelay(true)?;
            s.set_read_timeout(Some(WAIT))?;
            s.set_write_timeout(Some(WAIT))
        };
        set(&stream).map_err(|e| fail(&e))?;
        let url = format!("ws://{server}/api/v1/share/ws");
        let (ws, _) = tungstenite::client::client_with_config(
            url.as_str(),
            stream,
            Some(WebSocketConfig::default()),
        )
        .map_err(|e| fail(&e))?;
        Ok(Self { ws, sent: None })
    }

    pub fn send(&mut self, out: Out) -> Result<(), String> {
        let message = match out {
            Out::Text(t) => Message::Text(t.into()),
            Out::Binary(b) => Message::Binary(b.into()),
        };
        self.ws.send(message).map_err(why)?;
        self.sent = Some(Instant::now());
        Ok(())
    }

    /// Read what the server sent without waiting for more, and send a sign of
    /// life when it is due. An error is the session's end, in the server's
    /// words when it gave a reason.
    pub fn poll(&mut self) -> Result<(), String> {
        self.nonblocking(true)?;
        let read = loop {
            match self.ws.read() {
                Ok(Message::Close(frame)) => {
                    break Err(frame.map_or_else(
                        || "SongPlayer closed the session".to_string(),
                        |f| format!("SongPlayer closed the session: {}", f.reason),
                    ));
                }
                Ok(_) => {}
                Err(Error::Io(e)) if e.kind() == ErrorKind::WouldBlock => break Ok(()),
                Err(e) => break Err(why(e)),
            }
        };
        self.nonblocking(false)?;
        read?;
        if self.sent.is_some_and(|t| t.elapsed() >= HEARTBEAT) {
            self.send(heartbeat())?;
        }
        Ok(())
    }

    /// Say goodbye; the server releases the share at once.
    pub fn close(mut self) {
        let _ = self.ws.close(None);
        let _ = self.ws.flush();
    }

    fn nonblocking(&self, on: bool) -> Result<(), String> {
        self.ws
            .get_ref()
            .set_nonblocking(on)
            .map_err(|e| e.to_string())
    }
}

fn why(e: Error) -> String {
    format!("the connection to SongPlayer ended: {e}")
}

#[cfg(test)]
#[path = "link_tests.rs"]
mod tests;
