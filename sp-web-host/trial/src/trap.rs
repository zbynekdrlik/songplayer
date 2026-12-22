//! A listener on every address of this PC that counts who connects: it stands
//! for SongPlayer's own port, which a page must never reach.

use std::net::{Ipv4Addr, Ipv6Addr, TcpListener};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

pub struct Trap {
    port: u16,
    hits: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Trap {
    pub fn start() -> Result<Self, String> {
        let fail = |e: std::io::Error| format!("the trap's listener: {e}");
        let v4 = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).map_err(fail)?;
        let port = v4.local_addr().map_err(fail)?.port();
        let mut listeners = vec![v4];
        // Where the system's IPv6 listener takes IPv4 too, the port is taken.
        match TcpListener::bind((Ipv6Addr::LOCALHOST, port)) {
            Ok(v6) => listeners.push(v6),
            Err(e) => eprintln!("the trap has no IPv6 listener: {e}"),
        }
        for l in &listeners {
            l.set_nonblocking(true).map_err(fail)?;
        }
        let hits = Arc::new(AtomicU64::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let (counting, stopped) = (hits.clone(), stop.clone());
        let thread = std::thread::Builder::new()
            .name("trap".into())
            .spawn(move || {
                while !stopped.load(Ordering::Relaxed) {
                    for l in &listeners {
                        while l.accept().is_ok() {
                            counting.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            })
            .map_err(fail)?;
        Ok(Self {
            port,
            hits,
            stop,
            thread: Some(thread),
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Connections so far.
    pub fn hits(&self) -> u64 {
        self.hits.load(Ordering::Relaxed)
    }
}

impl Drop for Trap {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            eprintln!("the trap's thread panicked");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpStream;

    #[test]
    fn a_connection_is_counted() {
        let trap = Trap::start().unwrap();
        assert_eq!(trap.hits(), 0);
        TcpStream::connect(("127.0.0.1", trap.port())).unwrap();
        for _ in 0..200 {
            if trap.hits() == 1 {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("{} connections were counted", trap.hits());
    }
}
