//! #382: a Dante output on a named network adapter: the real stack on
//! loopback, the PC's adapters scripted (the adapter `Dante70` holds what
//! the test says).

use std::sync::Arc;

use super::*;
use crate::dante_guard::leg::{Iface, NoPlace};

/// The PC's addresses as the guard would have read them, changed by the
/// test between two polls.
#[derive(Clone, Default)]
struct FakePc {
    list: Arc<Mutex<Option<Arc<Vec<Iface>>>>>,
    /// Seconds since the test began.
    at_s: Arc<Mutex<u64>>,
}

impl FakePc {
    fn holds(&self, list: &[(&str, &str)]) {
        let list = list
            .iter()
            .map(|(name, ip)| Iface {
                name: name.to_string(),
                ip: ip.parse().unwrap(),
                prefix: 24,
                index: None,
            })
            .collect();
        *self.list.lock().unwrap() = Some(Arc::new(list));
    }

    fn passes(&self, s: u64) {
        *self.at_s.lock().unwrap() += s;
    }

    /// Windows knows `Dante70` and `Ethernet 4`.
    fn adapters(&self) -> Adapters {
        let (list, at_s) = (Arc::clone(&self.list), Arc::clone(&self.at_s));
        let from = Instant::now();
        Adapters {
            addresses: Box::new(move || list.lock().unwrap().clone()),
            now: Box::new(move || from + Duration::from_secs(*at_s.lock().unwrap())),
            exists: Box::new(|nic| Some(["Dante70", "Ethernet 4"].contains(&nic))),
        }
    }
}

fn nic(name: &str, ip: Option<&str>) -> DantePlace {
    DantePlace::Nic {
        name: name.into(),
        ip: ip.map(|ip| ip.parse().unwrap()),
    }
}

fn device_on(params: DanteParams, link: &DanteLink, pc: &FakePc) -> DanteDevice {
    DanteDevice::linked(params, link.clone()).with_adapters(pc.adapters())
}

#[test]
fn an_entry_that_names_its_adapter_is_built_on_it() {
    let entry = |nic: Option<&str>, ip: &str| {
        OutputEntry::dante(
            "out-4",
            "Dante",
            DanteDest {
                device: "songplayer-snv".into(),
                ip: ip.into(),
                nic: nic.map(str::to_string),
                latency_ms: None,
            },
        )
    };
    let place = |e: &OutputEntry| DanteParams::for_entry(e, 96_000).map(|p| p.place);
    assert_eq!(
        place(&entry(Some(" Dante70 "), "")),
        Ok(nic("Dante70", None))
    );
    assert_eq!(
        place(&entry(Some("Dante70"), "10.77.7.107")),
        Ok(nic("Dante70", Some("10.77.7.107")))
    );
    assert_eq!(
        place(&entry(None, "10.77.7.21")),
        Ok(DantePlace::Ip("10.77.7.21".parse().unwrap()))
    );
    assert!(place(&entry(None, "")).is_err());
}

/// No address yet, an unknown name, several addresses: each its own reason,
/// and the device takes nothing (the hold stays free for a successor).
#[test]
fn an_adapter_that_gives_no_address_is_a_named_wait() {
    let _one = ONE_DEVICE.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let pc = FakePc::default();
    let link = DanteLink::default();
    let open = |name: &str, ip: Option<&str>| {
        let params = DanteParams {
            place: nic(name, ip),
            ..params(dir.path(), test_ipv4())
        };
        let mut device = device_on(params, &link, &pc);
        let answer = device.open("", [0, 1]);
        assert!(device.hold.is_none(), "{answer:?}");
        answer.unwrap_err()
    };
    let no_address = |name: &str| Reason::Place(NoPlace::NoAddress { nic: name.into() });
    // The PC's addresses were never read.
    assert_eq!(open("Dante70", None), no_address("Dante70"));
    pc.holds(&[("Ethernet 4", "127.0.0.1")]);
    assert_eq!(open("Dante70", None), no_address("Dante70"));
    assert_eq!(
        open("Dante71", None),
        Reason::Place(NoPlace::NoAdapter {
            nic: "Dante71".into(),
            present: vec!["Ethernet 4".into()],
        })
    );
    // Listed, but no socket binds it yet (TEST-NET-1).
    pc.holds(&[("Dante70", "192.0.2.77")]);
    assert_eq!(open("Dante70", Some("192.0.2.77")), no_address("Dante70"));
    pc.holds(&[("Dante70", "127.0.0.2"), ("Dante70", "127.0.0.3")]);
    let many = Reason::Place(NoPlace::ManyAddresses {
        nic: "Dante70".into(),
        count: 2,
    });
    assert_eq!(open("Dante70", Some("10.77.7.107")), many);
}

/// A device on `Dante70` over the real stack, its entry naming 127.0.0.1.
struct Rig {
    pc: FakePc,
    link: DanteLink,
    device: DanteDevice,
    _slot: Slot,
    _dir: tempfile::TempDir,
}

const A: (&str, &str) = ("Dante70", "127.0.0.1");
const B: (&str, &str) = ("Dante70", "127.0.0.2");
const LAN: (&str, &str) = ("Ethernet 4", "10.77.9.21");

impl Rig {
    fn new(entry_ip: Option<&str>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let slot = claim_slot(test_ipv4());
        let (pc, link) = (FakePc::default(), DanteLink::default());
        let params = DanteParams {
            place: nic("dante70", entry_ip),
            ..on_slot(dir.path(), &slot)
        };
        let device = device_on(params, &link, &pc);
        Self {
            pc,
            link,
            device,
            _slot: slot,
            _dir: dir,
        }
    }

    /// Open and start; the address it runs on, or the reason it waits.
    fn start(&mut self) -> Result<String, Reason> {
        self.device.open("", [0, 1])?;
        let (_tx, rx) = rtrb::RingBuffer::new(1024);
        self.device.start(rx)?;
        Ok(self.link.figures().unwrap().ip)
    }

    /// `s` seconds pass on `list`, polled every one: whether it asked to
    /// start again.
    fn asks(&mut self, list: &[(&str, &str)], s: u64) -> bool {
        self.pc.holds(list);
        (0..=s).any(|k| {
            self.pc.passes(u64::from(k > 0));
            let ev = self.device.poll();
            assert!(!ev.reset, "the stack itself did not end");
            ev.address_changed
        })
    }
}

fn settling(ip: &str) -> Reason {
    Reason::Place(NoPlace::Settling {
        nic: "dante70".into(),
        ip: ip.parse().unwrap(),
    })
}

/// The plain renumbering, on the real stack: the device keeps running while
/// the address is away and follows the only new one by itself, once it has
/// held for 5 s; the start on it does not wait again.
#[test]
fn the_device_follows_its_adapters_address() {
    let _one = ONE_DEVICE.lock().unwrap_or_else(|e| e.into_inner());
    let mut rig = Rig::new(Some("127.0.0.1"));
    rig.pc.holds(&[LAN, A]);
    assert_eq!(rig.start(), Ok("127.0.0.1".into()));
    assert!(!rig.asks(&[LAN, A], 1));
    assert!(!rig.asks(&[LAN], 60), "away: it waits");
    assert!(!rig.asks(&[LAN, A], 1), "back: it ran on");
    assert!(!rig.asks(&[LAN, B], 4));
    assert!(rig.asks(&[LAN, B], 1));
    rig.device.close();
    assert_eq!(rig.link.figures(), None);
    assert_eq!(rig.start(), Ok("127.0.0.2".into()));
    // The entry still names the old address: it stays on the new one.
    assert!(!rig.asks(&[LAN, B], 60));
    rig.device.close();
}

/// Review of #382: one read without the entry's address (`if-addrs` lists
/// Preferred ones only) while the adapter holds another too: no restart.
#[test]
fn one_read_without_the_entrys_address_restarts_nothing() {
    let _one = ONE_DEVICE.lock().unwrap_or_else(|e| e.into_inner());
    let mut rig = Rig::new(Some("127.0.0.1"));
    rig.pc.holds(&[A, B]);
    assert_eq!(rig.start(), Ok("127.0.0.1".into()));
    assert!(!rig.asks(&[B], 1));
    assert!(!rig.asks(&[A, B], 60));
    // Away for longer than that: it goes to the other, and comes back.
    assert!(rig.asks(&[B], 5));
    rig.device.close();
    assert_eq!(rig.start(), Ok("127.0.0.2".into()));
    assert!(!rig.asks(&[A, B], 4));
    assert!(rig.asks(&[A, B], 1));
    rig.device.close();
    assert_eq!(rig.start(), Ok("127.0.0.1".into()));
    rig.device.close();
}

/// The same at the start: the other address alone is not taken before it
/// has held for 5 s, the entry's own at once.
#[test]
fn a_start_waits_for_the_entrys_address() {
    let _one = ONE_DEVICE.lock().unwrap_or_else(|e| e.into_inner());
    let mut rig = Rig::new(Some("127.0.0.1"));
    rig.pc.holds(&[B]);
    assert_eq!(rig.start(), Err(settling("127.0.0.2")));
    assert!(rig.device.hold.is_none());
    rig.pc.passes(4);
    assert_eq!(rig.start(), Err(settling("127.0.0.2")));
    rig.pc.holds(&[A, B]);
    assert_eq!(rig.start(), Ok("127.0.0.1".into()));
    rig.device.close();
    // Only the other one is there for good: it runs on it.
    let mut rig = Rig::new(Some("127.0.0.1"));
    rig.pc.holds(&[B]);
    assert_eq!(rig.start(), Err(settling("127.0.0.2")));
    rig.pc.passes(5);
    assert_eq!(rig.start(), Ok("127.0.0.2".into()));
    rig.device.close();
}

/// An entry with only an address behaves as before #382: it opens without
/// asking the PC's adapters and never follows one.
#[test]
fn a_typed_address_asks_no_adapter() {
    let _one = ONE_DEVICE.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let slot = claim_slot(test_ipv4());
    let pc = FakePc::default();
    let link = DanteLink::default();
    let mut device = device_on(on_slot(dir.path(), &slot), &link, &pc);
    device.open("", [0, 1]).unwrap();
    let (_tx, rx) = rtrb::RingBuffer::new(1024);
    device.start(rx).unwrap();
    pc.holds(&[("Dante70", "127.0.0.2")]);
    assert!(!device.poll().address_changed);
    device.close();
}
