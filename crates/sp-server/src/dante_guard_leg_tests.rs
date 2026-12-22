//! #382: the Dante adapter by its name, over scripted reads of the PC's
//! addresses (resolume-snv: LAN `Ethernet 4`, Dante `Dante70`).

use super::*;

fn ip(s: &str) -> Ipv4Addr {
    s.parse().unwrap()
}

fn at(name: &str, addr: &str, prefix: u8) -> Iface {
    Iface {
        name: name.to_string(),
        ip: ip(addr),
        prefix,
    }
}

fn dest(nic: Option<&str>, addr: &str) -> DanteDest {
    DanteDest {
        device: "songplayer-snv".into(),
        ip: addr.into(),
        nic: nic.map(str::to_string),
    }
}

fn nets(list: &[NicNets]) -> Vec<String> {
    list.iter()
        .flat_map(|n| n.nets.iter().map(Cidr::to_string))
        .collect()
}

#[test]
fn an_adapter_with_one_address_gives_it_whatever_the_typed_one_says() {
    let pc = [
        at("Ethernet 4", "10.77.9.21", 23),
        at("Dante70", "10.77.7.21", 24),
    ];
    assert_eq!(pick("Dante70", None, &pc), Ok(ip("10.77.7.21")));
    // The address stored before the renumbering does not hold it back.
    assert_eq!(
        pick("Dante70", Some(ip("10.77.7.107")), &pc),
        Ok(ip("10.77.7.21"))
    );
    assert_eq!(pick(" dante70 ", None, &pc), Ok(ip("10.77.7.21")));
}

#[test]
fn an_adapter_with_no_address_or_a_link_local_one_is_a_wait() {
    let none = NoPlace::NoAddress {
        nic: "Dante70".into(),
    };
    let lan = at("Ethernet 4", "10.77.9.21", 23);
    assert_eq!(
        pick("Dante70", None, std::slice::from_ref(&lan)),
        Err(none.clone())
    );
    let apipa = at("Dante70", "169.254.3.4", 16);
    assert_eq!(pick("Dante70", None, &[lan, apipa.clone()]), Err(none));
    // Beside a real address the link-local one does not count.
    let real = at("Dante70", "10.77.7.21", 24);
    assert_eq!(pick("Dante70", None, &[apipa, real]), Ok(ip("10.77.7.21")));
}

#[test]
fn of_several_addresses_the_typed_one_is_taken_and_none_is_guessed() {
    let pc = [
        at("Dante70", "10.77.7.21", 24),
        at("Dante70", "10.77.7.22", 24),
    ];
    assert_eq!(
        pick("Dante70", Some(ip("10.77.7.22")), &pc),
        Ok(ip("10.77.7.22"))
    );
    let many = NoPlace::ManyAddresses {
        nic: "Dante70".into(),
        count: 2,
    };
    assert_eq!(pick("Dante70", None, &pc), Err(many.clone()));
    assert_eq!(pick("Dante70", Some(ip("10.77.7.107")), &pc), Err(many));
}

#[test]
fn a_running_device_stays_waits_or_moves_with_its_adapter() {
    let was = ip("10.77.7.107");
    let lan = at("Ethernet 4", "10.77.9.21", 23);
    let old = at("Dante70", "10.77.7.107", 24);
    let new = at("Dante70", "10.77.7.21", 24);
    let on = |pc: &[Iface]| follow("Dante70", was, pc);
    assert_eq!(on(&[lan.clone(), old.clone()]), Follow::Held);
    // Both for a moment: the device keeps the one it runs on.
    assert_eq!(on(&[new.clone(), old]), Follow::Held);
    assert_eq!(on(std::slice::from_ref(&lan)), Follow::Gone);
    assert_eq!(on(&[at("Dante70", "169.254.3.4", 16)]), Follow::Gone);
    assert_eq!(on(&[lan, new]), Follow::Moved);
    // Its address on ANOTHER adapter is not its own any more.
    assert_eq!(on(&[at("Ethernet 4", "10.77.7.107", 24)]), Follow::Gone);
}

#[test]
fn the_reasons_have_their_codes_and_name_the_adapter() {
    let no_adapter = NoPlace::NoAdapter {
        nic: "Dante71".into(),
        present: vec!["Ethernet 4".into(), "Dante70".into()],
    };
    assert_eq!(no_adapter.code(), "no_adapter");
    assert_eq!(
        no_adapter.text(),
        "no network adapter of this PC is named \"Dante71\" (adapters with an address: Ethernet 4, Dante70)"
    );
    let alone = NoPlace::NoAdapter {
        nic: "x".into(),
        present: vec![],
    };
    assert!(alone.text().ends_with("(adapters with an address: none)"));
    let no_address = NoPlace::NoAddress {
        nic: "Dante70".into(),
    };
    assert_eq!(no_address.code(), "no_address");
    assert_eq!(
        no_address.text(),
        "the network adapter \"Dante70\" has no IPv4 address yet"
    );
    let many = NoPlace::ManyAddresses {
        nic: "Dante70".into(),
        count: 2,
    };
    assert_eq!(many.code(), "many_addresses");
    assert!(many.text().contains("\"Dante70\" has 2 IPv4 addresses"));
}

#[test]
fn the_adapters_with_an_address_are_named_once() {
    let pc = [
        at("Ethernet 4", "10.77.9.21", 23),
        at("Dante70", "10.77.7.21", 24),
        at("Dante70", "10.77.7.22", 24),
    ];
    assert_eq!(names(&pc), ["Ethernet 4", "Dante70"]);
}

#[test]
fn a_named_adapters_subnets_follow_it_and_stay_while_it_has_none() {
    let outputs = [dest(Some("Dante70"), "10.77.7.107")];
    let lan = at("Ethernet 4", "10.77.9.21", 23);
    let first = nic_nets(
        &outputs,
        &[lan.clone(), at("Dante70", "10.77.7.107", 24)],
        &[],
    );
    assert_eq!(nets(&first), ["10.77.7.0/24"]);
    // Gone, or only link-local: the last subnet stays.
    let gone = nic_nets(&outputs, std::slice::from_ref(&lan), &first);
    assert_eq!(gone, first);
    let apipa = nic_nets(&outputs, &[at("Dante70", "169.254.1.1", 16)], &gone);
    assert_eq!(apipa, first);
    // Renumbered into another network: that one, not the old.
    let moved = nic_nets(&outputs, &[lan, at("Dante70", "10.88.7.21", 24)], &apipa);
    assert_eq!(nets(&moved), ["10.88.7.0/24"]);
    // Another adapter named: nothing of the old one is kept.
    let other = nic_nets(&[dest(Some("Dante71"), "")], &[], &moved);
    assert_eq!(nets(&other), Vec::<String>::new());
    // Every address of the adapter is Dante's; a loopback never is.
    let two = [
        at("Dante70", "10.77.7.21", 24),
        at("Dante70", "10.78.0.5", 16),
        at("Dante70", "127.0.0.1", 8),
    ];
    assert_eq!(
        nets(&nic_nets(&outputs, &two, &[])),
        ["10.77.7.0/24", "10.78.0.0/16"]
    );
    assert_eq!(nic_nets(&[dest(None, "10.77.7.21")], &two, &[]), vec![]);
}

#[test]
fn a_typed_address_nobody_holds_leaves_the_dante_card_unknown() {
    let pc = [
        at("Ethernet 4", "10.77.9.21", 23),
        at("Dante70", "10.77.7.21", 24),
    ];
    let known =
        |outputs: &[DanteDest], pc: &[Iface]| all_known(outputs, pc, &nic_nets(outputs, pc, &[]));
    assert!(known(&[], &pc));
    assert!(known(&[dest(None, "10.77.7.21")], &pc));
    assert!(!known(&[dest(None, "10.77.7.107")], &pc));
    // The named adapter is known, its stale typed address says nothing.
    assert!(known(&[dest(Some("Dante70"), "10.77.7.107")], &pc));
    // Named, but no such adapter holds an address, whoever holds the typed.
    assert!(!known(&[dest(Some("Dante71"), "10.77.7.21")], &pc));
    // On a LAN lease alone it is known: its address is that one.
    let lease = [
        at("Ethernet 4", "10.77.9.21", 23),
        at("Dante70", "10.77.9.50", 23),
    ];
    assert!(known(&[dest(Some("Dante70"), "")], &lease));
}

#[test]
fn the_environment_checks_legs_are_the_current_addresses() {
    let pc = [
        at("Dante70", "10.77.7.21", 24),
        at("Two", "10.1.0.1", 24),
        at("Two", "10.2.0.1", 24),
    ];
    let legs_of = |d: DanteDest| legs(&[d], &pc);
    assert_eq!(
        legs_of(dest(None, "10.77.7.107")),
        (vec![ip("10.77.7.107")], vec![])
    );
    assert_eq!(
        legs_of(dest(Some("Dante70"), "10.77.7.107")),
        (vec![ip("10.77.7.21")], vec![])
    );
    assert_eq!(
        legs_of(dest(Some("Two"), "")),
        (vec![ip("10.1.0.1"), ip("10.2.0.1")], vec![])
    );
    assert_eq!(
        legs_of(dest(Some("Two"), "10.2.0.1")),
        (vec![ip("10.2.0.1")], vec![])
    );
    assert_eq!(
        legs_of(dest(Some("Gone"), "10.77.7.21")),
        (vec![], vec!["Gone".to_string()])
    );
}
