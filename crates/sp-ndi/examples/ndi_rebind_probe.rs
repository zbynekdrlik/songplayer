//! #357: after `NDIlib_destroy()` then `NDIlib_initialize()` in the SAME
//! process, does the NDI runtime bind the PC's CURRENT addresses, one added
//! after the first init included?
//!
//! `.github/workflows/ndi-rebind-probe.yml` runs it on a hosted Windows
//! runner, never on a production PC: it starts the probe with a marker path,
//! adds a TEST-NET address to the runner's adapter, then writes the marker.
//! It is not part of SongPlayer.
//!
//! Usage: `ndi_rebind_probe <marker file> <watched IPv4>`
//!
//! 1. `NDIlib_initialize` through SongPlayer's own path (`NdiLib::open`,
//!    then an `NdiRuntime` span, without the #60 network-ready wait), and
//!    one sender `rebind-probe`;
//! 2. `initial`: this process's UDP endpoints (the 5353 ones are the NDI
//!    runtime's own mDNS), read once a non-empty 5353 set held 2 s, at most
//!    20 s;
//! 3. `marker`: waits for the marker file, at most 120 s;
//! 4. `before_reinit`: the endpoints again, watched up to 10 s for the
//!    watched address (the runtime taking it up on its own);
//! 5. `reinit`: the re-init as SongPlayer does it (#357): the sender and
//!    the backend dropped, which ends the span (its last holder:
//!    `NDIlib_destroy`), a new span started (`NDIlib_initialize`; timed
//!    together), the backend and the sender made again;
//! 6. `after_reinit`: the endpoints, watched up to 30 s for the address;
//! 7. `find`: what one `NDIlib_find` lists over 5 s.
//!
//! Each phase is ONE JSON line on stdout. Exit 0 once every phase ran: the
//! verdict is the workflow's. Any failure exits non-zero with its reason on
//! stderr.

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    match probe::run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("ndi_rebind_probe: FAILED: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(windows))]
fn main() -> std::process::ExitCode {
    eprintln!(
        "ndi_rebind_probe: Windows only (it reads the NDI runtime's own sockets with \
         GetExtendedUdpTable)"
    );
    std::process::ExitCode::from(2)
}

#[cfg(windows)]
mod probe {
    use std::io::Write as _;
    use std::net::Ipv4Addr;
    use std::path::Path;
    use std::sync::Arc;
    use std::thread::sleep;
    use std::time::{Duration, Instant};

    use sp_ndi::{
        NdiLib, NdiRuntime, NdiSender, NdiSourceFinder, RealNdiBackend, RealNdiSourceFinder,
    };

    const SENDER_NAME: &str = "rebind-probe";
    const MDNS_PORT: u16 = 5353;
    const POLL: Duration = Duration::from_millis(200);
    const SETTLE_HOLD: Duration = Duration::from_secs(2);
    const SETTLE_MAX: Duration = Duration::from_secs(20);
    const MARKER_MAX: Duration = Duration::from_secs(120);
    const BEFORE_WATCH: Duration = Duration::from_secs(10);
    const AFTER_WATCH: Duration = Duration::from_secs(30);
    const FIND_FOR: Duration = Duration::from_secs(5);
    const FIND_WAIT_MS: u32 = 1000;

    /// One UDP endpoint of this process: local address, local port.
    type Endpoint = (Ipv4Addr, u16);

    pub fn run() -> Result<(), String> {
        let mut args = std::env::args().skip(1);
        let (Some(marker), Some(watch_arg), None) = (args.next(), args.next(), args.next()) else {
            return Err("usage: ndi_rebind_probe <marker file> <watched IPv4>".into());
        };
        let watch: Ipv4Addr = watch_arg
            .parse()
            .map_err(|e| format!("the watched address {watch_arg:?}: {e}"))?;
        let marker = Path::new(&marker);
        if exists(marker)? {
            return Err(format!(
                "the marker {} exists before the probe started",
                marker.display()
            ));
        }
        let t0 = Instant::now();

        let lib = Arc::new(NdiLib::open().map_err(|e| format!("opening the NDI runtime: {e}"))?);
        let backend = Arc::new(RealNdiBackend::new(start(&lib)?));
        let sender = make_sender(&backend)?;
        let (initial, settled) = settle()?;
        emit_endpoints("initial", t0, watch, &initial, Some(settled))?;

        let waited = Instant::now();
        while !exists(marker)? {
            if waited.elapsed() >= MARKER_MAX {
                return Err(format!(
                    "no marker {} within {} s",
                    marker.display(),
                    MARKER_MAX.as_secs()
                ));
            }
            sleep(POLL);
        }
        line(&format!(
            r#"{{"phase":"marker","t_ms":{},"waited_ms":{}}}"#,
            t0.elapsed().as_millis(),
            waited.elapsed().as_millis()
        ))?;

        let before = watch_for(watch, BEFORE_WATCH)?;
        emit_endpoints("before_reinit", t0, watch, &before, None)?;

        let reinit = Instant::now();
        // The span's last holder is the backend (no finder or receiver was
        // made yet): dropping the sender, then the backend, ends it.
        let span = Arc::downgrade(backend.runtime());
        drop(sender);
        drop(backend);
        if span.strong_count() != 0 {
            return Err("the first span outlived its last holder: no NDIlib_destroy".into());
        }
        let backend = Arc::new(RealNdiBackend::new(start(&lib)?));
        let reinit_ms = reinit.elapsed().as_millis();
        let sender = make_sender(&backend)?;
        line(&format!(
            r#"{{"phase":"reinit","t_ms":{},"destroy_initialize_ms":{reinit_ms}}}"#,
            t0.elapsed().as_millis()
        ))?;

        let after = watch_for(watch, AFTER_WATCH)?;
        emit_endpoints("after_reinit", t0, watch, &after, None)?;

        let finder = RealNdiSourceFinder::new(Arc::clone(backend.runtime()))
            .ok_or("NDIlib_find_create_v2 returned no finder")?;
        let finding = Instant::now();
        let mut sources = Vec::new();
        while finding.elapsed() < FIND_FOR {
            sources = finder.current_sources(FIND_WAIT_MS);
        }
        let listed: Vec<String> = sources
            .iter()
            .map(|s| {
                format!(
                    r#"{{"name":{},"url":{}}}"#,
                    json_str(&s.name),
                    json_str(&s.url)
                )
            })
            .collect();
        line(&format!(
            r#"{{"phase":"find","t_ms":{},"sources":[{}]}}"#,
            t0.elapsed().as_millis(),
            listed.join(",")
        ))?;

        // Every NDI object, then the span's last holder (NDIlib_destroy),
        // then the library.
        drop(finder);
        drop(sender);
        drop(backend);
        drop(lib);
        Ok(())
    }

    fn start(lib: &Arc<NdiLib>) -> Result<Arc<NdiRuntime>, String> {
        NdiRuntime::start(Arc::clone(lib)).map_err(|e| format!("NDIlib_initialize: {e}"))
    }

    fn make_sender(backend: &Arc<RealNdiBackend>) -> Result<NdiSender<RealNdiBackend>, String> {
        NdiSender::new_with_clocking(Arc::clone(backend), SENDER_NAME, false, false)
            .map_err(|e| format!("creating the sender {SENDER_NAME:?}: {e}"))
    }

    fn exists(path: &Path) -> Result<bool, String> {
        path.try_exists()
            .map_err(|e| format!("reading the marker {}: {e}", path.display()))
    }

    /// Read until this process's 5353 set is non-empty and unchanged for
    /// `SETTLE_HOLD`, at most `SETTLE_MAX`: the last read, and whether it
    /// settled.
    fn settle() -> Result<(Vec<Endpoint>, bool), String> {
        let start = Instant::now();
        let mut last = own_udp_endpoints()?;
        let mut held_since = Instant::now();
        loop {
            if !mdns(&last).is_empty() && held_since.elapsed() >= SETTLE_HOLD {
                return Ok((last, true));
            }
            if start.elapsed() >= SETTLE_MAX {
                return Ok((last, false));
            }
            sleep(POLL);
            let now = own_udp_endpoints()?;
            if mdns(&now) != mdns(&last) {
                held_since = Instant::now();
            }
            last = now;
        }
    }

    /// Read until a 5353 endpoint holds `addr`, at most `bound`: the last read.
    fn watch_for(addr: Ipv4Addr, bound: Duration) -> Result<Vec<Endpoint>, String> {
        let start = Instant::now();
        loop {
            let set = own_udp_endpoints()?;
            if mdns(&set).contains(&addr) || start.elapsed() >= bound {
                return Ok(set);
            }
            sleep(POLL);
        }
    }

    /// The local addresses of the 5353 endpoints, sorted, each once.
    fn mdns(set: &[Endpoint]) -> Vec<Ipv4Addr> {
        let mut addrs: Vec<Ipv4Addr> = set
            .iter()
            .filter(|(_, port)| *port == MDNS_PORT)
            .map(|(addr, _)| *addr)
            .collect();
        addrs.sort();
        addrs.dedup();
        addrs
    }

    fn emit_endpoints(
        phase: &str,
        t0: Instant,
        watch: Ipv4Addr,
        set: &[Endpoint],
        settled: Option<bool>,
    ) -> Result<(), String> {
        let mdns_addrs = mdns(set);
        let mdns_json: Vec<String> = mdns_addrs.iter().map(|a| format!("\"{a}\"")).collect();
        let udp_json: Vec<String> = set.iter().map(|(a, p)| format!("\"{a}:{p}\"")).collect();
        let settled_json = match settled {
            Some(s) => format!(r#","settled":{s}"#),
            None => String::new(),
        };
        line(&format!(
            r#"{{"phase":"{phase}","t_ms":{},"pid":{},"watch":"{watch}","has_watch":{}{settled_json},"mdns":[{}],"udp":[{}]}}"#,
            t0.elapsed().as_millis(),
            std::process::id(),
            mdns_addrs.contains(&watch),
            mdns_json.join(","),
            udp_json.join(",")
        ))
    }

    /// One JSON line on stdout, flushed.
    fn line(json: &str) -> Result<(), String> {
        let mut out = std::io::stdout().lock();
        writeln!(out, "{json}")
            .and_then(|()| out.flush())
            .map_err(|e| format!("writing stdout: {e}"))
    }

    /// `s` as a JSON string literal.
    fn json_str(s: &str) -> String {
        let mut out = String::with_capacity(s.len() + 2);
        out.push('"');
        for c in s.chars() {
            match c {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                c if u32::from(c) < 0x20 => out.push_str(&format!("\\u{:04x}", u32::from(c))),
                c => out.push(c),
            }
        }
        out.push('"');
        out
    }

    /// This process's IPv4 UDP endpoints (`GetExtendedUdpTable`,
    /// `UDP_TABLE_OWNER_PID`, filtered to our PID), sorted.
    fn own_udp_endpoints() -> Result<Vec<Endpoint>, String> {
        use std::mem::{offset_of, size_of};
        use windows::Win32::Foundation::{BOOL, ERROR_INSUFFICIENT_BUFFER, NO_ERROR};
        use windows::Win32::NetworkManagement::IpHelper::{
            GetExtendedUdpTable, MIB_UDPROW_OWNER_PID, MIB_UDPTABLE_OWNER_PID, UDP_TABLE_OWNER_PID,
        };
        use windows::Win32::Networking::WinSock::AF_INET;

        let pid = std::process::id();
        // u32 words: the table's own alignment (every field is a u32).
        let mut words: Vec<u32> = vec![0; 4096];
        for _ in 0..8 {
            let bytes = words.len() * size_of::<u32>();
            let mut size = u32::try_from(bytes)
                .map_err(|_| "the UDP table buffer is over 4 GiB".to_string())?;
            // SAFETY: `words` holds `size` writable bytes, aligned for the table.
            let rc = unsafe {
                GetExtendedUdpTable(
                    Some(words.as_mut_ptr().cast()),
                    &mut size,
                    BOOL(0),
                    u32::from(AF_INET.0),
                    UDP_TABLE_OWNER_PID,
                    0,
                )
            };
            if rc == ERROR_INSUFFICIENT_BUFFER.0 {
                // The table is larger (or grew since the last read): its size
                // and room for more.
                words = vec![0; (size as usize).div_ceil(size_of::<u32>()) + 1024];
                continue;
            }
            if rc != NO_ERROR.0 {
                return Err(format!("GetExtendedUdpTable failed: error {rc}"));
            }
            let table = words.as_ptr().cast::<MIB_UDPTABLE_OWNER_PID>();
            // SAFETY: NO_ERROR: the call wrote a table at the start of `words`.
            let count = unsafe { (*table).dwNumEntries } as usize;
            let rows_at = offset_of!(MIB_UDPTABLE_OWNER_PID, table);
            if rows_at + count * size_of::<MIB_UDPROW_OWNER_PID>() > bytes {
                return Err(format!(
                    "GetExtendedUdpTable reported {count} rows, more than its {bytes} bytes hold"
                ));
            }
            // SAFETY: `count` rows follow the count inside `words` (checked
            // above); the raw place keeps the whole buffer's provenance.
            let rows = unsafe {
                std::slice::from_raw_parts(
                    (&raw const (*table).table).cast::<MIB_UDPROW_OWNER_PID>(),
                    count,
                )
            };
            let mut own: Vec<Endpoint> = rows
                .iter()
                .filter(|row| row.dwOwningPid == pid)
                .map(|row| {
                    // Both in network byte order; the port in the low 16 bits.
                    (
                        Ipv4Addr::from(u32::from_be(row.dwLocalAddr)),
                        u16::from_be(row.dwLocalPort as u16),
                    )
                })
                .collect();
            own.sort();
            return Ok(own);
        }
        Err("GetExtendedUdpTable: the table kept growing over 8 reads".into())
    }
}
