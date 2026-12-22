//! #382: a Dante output on a named network adapter: the real stack on
//! loopback, the PC's adapters scripted (the adapter `Dante70` holds what
//! the test says).

use std::sync::Arc;

use super::*;
use crate::dante_guard::leg::{Iface, NoPlace};

/// The PC's addresses as the guard would have read them, changed by the
/// test between two polls.
#[derive(Clone, Default)]
struct FakePc(Arc<Mutex<Option<Arc<Vec<Iface>>>>>);

impl FakePc {
    fn holds(&self, list: &[(&str, &str)]) {
        let list = list
            .iter()
            .map(|(name, ip)| Iface {
                name: name.to_string(),
                ip: ip.parse().unwrap(),
                prefix: 24,
            })
            .collect();
        *self.0.lock().unwrap() = Some(Arc::new(list));
    }

    /// Windows knows `Dante70` and `Ethernet 4`.
    fn adapters(&self) -> Adapters {
        let list = self.clone();
        Adapters {
            addresses: Box::new(move || list.0.lock().unwrap().clone()),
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
    let mut open = |name: &str, ip: Option<&str>| {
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
    assert_eq!(open("Dante70", None), no_address("Dante70"));
    pc.holds(&[("Dante70", "127.0.0.2"), ("Dante70", "127.0.0.3")]);
    let many = Reason::Place(NoPlace::ManyAddresses {
        nic: "Dante70".into(),
        count: 2,
    });
    assert_eq!(open("Dante70", Some("10.77.7.107")), many);
}

/// The renumbering, on the real stack: the device runs on the adapter's
/// address whatever the stored one says, keeps running while the address is
/// away, and asks for a start on the new one.
#[test]
fn the_device_follows_its_adapters_address() {
    let _one = ONE_DEVICE.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let slot = claim_slot(test_ipv4());
    let pc = FakePc::default();
    pc.holds(&[("Ethernet 4", "10.77.9.21"), ("Dante70", "127.0.0.1")]);
    let link = DanteLink::default();
    let params = DanteParams {
        place: nic("dante70", Some("10.77.7.107")),
        ..on_slot(dir.path(), &slot)
    };
    let mut device = device_on(params, &link, &pc);
    device.open("", [0, 1]).unwrap();
    let (_tx, rx) = rtrb::RingBuffer::new(1024);
    device.start(rx).unwrap();
    assert_eq!(link.figures().unwrap().ip, "127.0.0.1");
    let mut asks = |list: &[(&str, &str)]| {
        pc.holds(list);
        let ev = device.poll();
        assert!(!ev.reset, "the stack itself did not end");
        ev.address_changed
    };
    assert!(!asks(&[("Dante70", "127.0.0.1")]));
    assert!(!asks(&[("Ethernet 4", "10.77.9.21")]), "away: it waits");
    assert!(!asks(&[("Dante70", "127.0.0.1")]), "back: it ran on");
    assert!(
        !asks(&[("Dante70", "127.0.0.1"), ("Dante70", "127.0.0.2")]),
        "both for a moment"
    );
    assert!(asks(&[("Dante70", "127.0.0.2")]));
    device.close();
    assert_eq!(link.figures(), None);
    // The reopen takes the new address.
    device.open("", [0, 1]).unwrap();
    assert_eq!(device.at, Some(Ipv4Addr::new(127, 0, 0, 2)));
    device.close();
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
