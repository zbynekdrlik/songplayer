//! #255 item C: the live guard and the HTTP accept filter over REAL sockets
//! on 127.0.0.1. A refused set holding `127.0.0.1/8` (an address and its
//! prefix, as an interface gives it) stands in for the Dante network.
//! Every wait is bounded.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::routing::get;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use super::super::Cidr;
use super::{DanteGuard, DanteRefusals, GuardedListener, Side};

const TIMEOUT: Duration = Duration::from_secs(10);

fn guard(set: &[&str]) -> Arc<DanteGuard> {
    Arc::new(DanteGuard::new(
        set.iter().map(|s| Cidr::parse(s).unwrap()).collect(),
    ))
}

/// An axum server on 127.0.0.1 behind the guard, answering `GET /` "ok".
async fn http_server(guard: Arc<DanteGuard>) -> SocketAddr {
    let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = tcp.local_addr().unwrap();
    let listener = GuardedListener::new(tcp, guard, Side::Http);
    let router = Router::new().route("/", get(|| async { "ok" }));
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    addr
}

/// Everything the server sends back to a plain `GET /` before it closes
/// (a reset reads as the bytes read until then).
async fn get_root(addr: SocketAddr) -> Vec<u8> {
    tokio::time::timeout(TIMEOUT, async {
        let mut s = TcpStream::connect(addr).await.unwrap();
        let _ = s
            .write_all(b"GET / HTTP/1.1\r\nHost: sp\r\nConnection: close\r\n\r\n")
            .await;
        let mut got = Vec::new();
        let mut buf = [0u8; 1024];
        loop {
            match s.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => got.extend_from_slice(&buf[..n]),
            }
        }
        got
    })
    .await
    .expect("the server neither answered nor closed in time")
}

#[tokio::test]
async fn a_connection_on_a_refused_subnet_is_closed_unanswered_and_counted() {
    let g = guard(&["10.77.7.0/24", "127.0.0.1/8"]);
    let addr = http_server(Arc::clone(&g)).await;
    assert_eq!(get_root(addr).await, b"");
    assert_eq!(get_root(addr).await, b"");
    assert_eq!(g.refusals(), DanteRefusals { http: 2, https: 0 });
}

#[tokio::test]
async fn a_connection_outside_the_set_is_served() {
    let g = guard(&["10.77.7.0/24"]);
    let addr = http_server(Arc::clone(&g)).await;
    let answer = String::from_utf8(get_root(addr).await).unwrap();
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    assert!(answer.ends_with("ok"), "{answer}");
    assert_eq!(g.refusals(), DanteRefusals::default());
}

#[tokio::test]
async fn the_set_changes_live_between_connections() {
    let g = guard(&[]);
    let addr = http_server(Arc::clone(&g)).await;
    assert!(!get_root(addr).await.is_empty());
    assert!(g.set_subnets(vec![Cidr::parse("127.0.0.1/8").unwrap()]));
    assert_eq!(get_root(addr).await, b"");
    assert!(g.set_subnets(vec![]));
    assert!(!get_root(addr).await.is_empty());
    assert_eq!(g.refusals().http, 1);
}

#[test]
fn set_subnets_reports_a_change_only() {
    let g = guard(&["10.77.7.0/24"]);
    assert!(!g.set_subnets(vec![Cidr::parse("10.77.7.0/24").unwrap()]));
    assert!(g.set_subnets(vec![Cidr::parse("10.77.8.0/24").unwrap()]));
    assert_eq!(g.subnets(), vec![Cidr::parse("10.77.8.0/24").unwrap()]);
}

#[test]
fn the_http_listener_counts_its_refusals_and_an_unreadable_address_is_served() {
    let g = guard(&["10.77.7.107/24"]);
    let dante: SocketAddr = "10.77.7.107:8920".parse().unwrap();
    let lan: SocketAddr = "10.77.9.201:8920".parse().unwrap();
    let peer: SocketAddr = "10.77.7.5:50000".parse().unwrap();
    assert!(g.refuse(Side::Http, Ok(dante), peer));
    assert!(g.refuse(Side::Http, Ok(dante), peer));
    assert!(!g.refuse(Side::Http, Ok(lan), peer));
    let unreadable = Err(std::io::Error::other("gone"));
    assert!(!g.refuse(Side::Http, unreadable, peer));
    assert_eq!(g.refusals(), DanteRefusals { http: 2, https: 0 });
    // #410: the facade's `remote` counter left the wire with the facade.
    assert_eq!(
        serde_json::to_value(g.refusals()).unwrap(),
        serde_json::json!({"http": 2, "https": 0})
    );
}

/// #404: the HTTPS listener's refusals are its own: counted apart, and named
/// in the log, each listener with its own once-a-minute line.
#[test]
fn each_listener_counts_and_names_its_own_refusals() {
    let g = guard(&["10.77.7.107/24"]);
    let local = |port: u16| -> SocketAddr { format!("10.77.7.107:{port}").parse().unwrap() };
    let peer: SocketAddr = "10.77.7.5:50000".parse().unwrap();
    let cap = crate::test_log::Captured::default();
    tracing::subscriber::with_default(crate::test_log::capturing(&cap), || {
        assert!(g.refuse(Side::Http, Ok(local(8920)), peer));
        assert!(g.refuse(Side::Https, Ok(local(443)), peer));
        assert!(g.refuse(Side::Https, Ok(local(443)), peer));
    });
    assert_eq!(g.refusals(), DanteRefusals { http: 1, https: 2 });
    let lines = cap.lines_with("dante guard: refused");
    assert_eq!(lines.len(), 2, "one a minute for each: {lines:?}");
    assert!(
        lines[0].contains("listener=\"http\"") && lines[0].contains("local=10.77.7.107:8920"),
        "{lines:?}"
    );
    assert!(
        lines[1].contains("listener=\"https\"") && lines[1].contains("local=10.77.7.107:443"),
        "{lines:?}"
    );
}

#[tokio::test]
async fn the_guarded_listener_reports_its_own_address() {
    let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = tcp.local_addr().unwrap();
    let listener = GuardedListener::new(tcp, guard(&[]), Side::Http);
    assert_eq!(axum::serve::Listener::local_addr(&listener).unwrap(), addr);
}

#[test]
fn the_global_guard_is_one_instance() {
    assert!(Arc::ptr_eq(super::global(), super::global()));
}

// --- #382: the guard over reads of the PC's addresses ----------------------

use std::sync::atomic::{AtomicUsize, Ordering};

use super::super::leg::Iface;
use sp_core::audio_outputs::DanteDest;

fn at(name: &str, addr: &str, prefix: u8) -> Iface {
    Iface {
        name: name.to_string(),
        ip: addr.parse().unwrap(),
        prefix,
        index: None,
    }
}

fn dest(nic: Option<&str>, addr: &str) -> DanteDest {
    DanteDest {
        device: "songplayer-snv".into(),
        ip: addr.into(),
        nic: nic.map(str::to_string),
        latency_ms: None,
    }
}

fn shown(set: &[Cidr]) -> Vec<String> {
    set.iter().map(Cidr::to_string).collect()
}

/// The guard sees the named adapter's address of THIS read: a renumbering
/// needs no new setting, and NDI and the LAN services judge the new Dante
/// address at once.
#[test]
fn the_refused_set_follows_a_named_adapter_from_read_to_read() {
    let g = DanteGuard::default();
    g.configure(vec![], vec![dest(Some("Dante70"), "")]);
    let lan = at("Ethernet 4", "10.77.9.201", 23);
    let v = g
        .observe(|| Ok(vec![lan.clone(), at("Dante70", "10.77.7.107", 24)]))
        .unwrap();
    assert_eq!(shown(&v.refused), ["10.77.7.0/24"]);
    assert!(v.known);
    // The leg drops its address: still refused.
    let v = g.observe(|| Ok(vec![lan.clone()])).unwrap();
    assert_eq!(shown(&v.refused), ["10.77.7.0/24"]);
    let v = g
        .observe(|| Ok(vec![lan.clone(), at("Dante70", "10.88.7.21", 24)]))
        .unwrap();
    assert_eq!(shown(&v.refused), ["10.88.7.0/24"]);
    assert_eq!(shown(&g.subnets()), ["10.88.7.0/24"]);
    let peer: SocketAddr = "10.88.7.5:50000".parse().unwrap();
    assert!(g.refuse(Side::Http, Ok("10.88.7.21:8920".parse().unwrap()), peer));
}

/// An entry with only an address reads as before #382: its subnet from the
/// adapter that holds it, kept while nobody does.
#[test]
fn a_typed_address_keeps_its_subnet_as_before() {
    let g = DanteGuard::default();
    g.configure(
        vec![Cidr::parse("192.168.70.0/24").unwrap()],
        vec![dest(None, "10.77.7.107")],
    );
    let v = g
        .observe(|| Ok(vec![at("Dante70", "10.77.7.107", 24)]))
        .unwrap();
    assert_eq!(shown(&v.refused), ["192.168.70.0/24", "10.77.7.0/24"]);
    assert!(v.known);
    let v = g.observe(|| Ok(vec![])).unwrap();
    assert_eq!(shown(&v.refused), ["192.168.70.0/24", "10.77.7.0/24"]);
    assert!(
        !v.known,
        "nobody holds it: which card is Dante's is unknown"
    );
}

/// Before the outputs were read nothing is known, and a failed read of the
/// addresses changes nothing.
#[test]
fn an_unread_guard_knows_nothing_and_a_failed_read_keeps_the_set() {
    let g = DanteGuard::new(vec![Cidr::parse("10.77.7.0/24").unwrap()]);
    let v = g.observe(|| Ok(vec![])).unwrap();
    assert!(!v.known);
    assert_eq!(shown(&v.refused), ["10.77.7.0/24"]);
    g.configure(vec![], vec![dest(Some("Dante70"), "")]);
    g.observe(|| Ok(vec![at("Dante70", "10.77.7.21", 24)]))
        .unwrap();
    let before = g.adapters().unwrap();
    assert!(g.observe(|| Err(std::io::Error::other("no list"))).is_err());
    assert_eq!(shown(&g.subnets()), ["10.77.7.0/24"]);
    assert!(Arc::ptr_eq(&before, &g.adapters().unwrap()));
}

/// The Dante output's thread asks at every poll: an unchanged list is the
/// same `Arc`, a changed one another.
#[test]
fn an_unchanged_list_of_addresses_is_the_same_one() {
    let g = DanteGuard::default();
    assert!(g.adapters().is_none());
    let pc = vec![at("Dante70", "10.77.7.21", 24)];
    g.observe(|| Ok(pc.clone())).unwrap();
    let first = g.adapters().unwrap();
    g.observe(|| Ok(pc.clone())).unwrap();
    assert!(Arc::ptr_eq(&first, &g.adapters().unwrap()));
    g.observe(|| Ok(vec![])).unwrap();
    assert!(g.adapters().unwrap().is_empty());
}

/// Review of #382: a name Windows does not know (a typo, a renamed adapter)
/// with the address beside it: the address is refused like a typed one, with
/// the subnet of the adapter that holds it, and nothing is guessed.
#[test]
fn an_unknown_adapters_typed_address_is_still_refused() {
    let lan = at("Ethernet 4", "10.77.9.21", 23);
    let g = DanteGuard::default();
    g.configure(vec![], vec![dest(Some("Dante7O"), "10.77.7.21")]);
    let v = g
        .observe(|| Ok(vec![lan.clone(), at("Dante70", "10.77.7.21", 24)]))
        .unwrap();
    assert_eq!(shown(&v.refused), ["10.77.7.0/24"]);
    assert!(!v.known, "the named adapter was never seen");
    // Its address gone: as a typed one, the last subnet is kept.
    let v = g.observe(|| Ok(vec![lan.clone()])).unwrap();
    assert_eq!(shown(&v.refused), ["10.77.7.0/24"]);
    // Never held by anybody: itself alone.
    let g = DanteGuard::default();
    g.configure(vec![], vec![dest(Some("Dante70"), "10.77.7.21")]);
    let v = g.observe(|| Ok(vec![lan.clone()])).unwrap();
    assert_eq!(shown(&v.refused), ["10.77.7.21/32"]);
    assert!(!v.known);
    // Seen once, the adapter decides and its typed address no more.
    let v = g
        .observe(|| Ok(vec![lan.clone(), at("Dante70", "10.88.7.21", 24)]))
        .unwrap();
    assert_eq!(shown(&v.refused), ["10.88.7.0/24"]);
    assert!(v.known);
    // Gone again: its card is known by the kept subnet.
    let v = g.observe(|| Ok(vec![lan])).unwrap();
    assert_eq!(shown(&v.refused), ["10.88.7.0/24"]);
    assert!(v.known);
}

/// Review of #382: the switch port gave the Dante adapter a lease of the LAN.
/// Only that one address is refused, the dashboard on the LAN adapter lives,
/// and the LAN's subnet is never kept.
#[test]
fn a_lan_lease_on_the_named_adapter_never_refuses_the_lan() {
    let lan = at("Ethernet 4", "10.77.9.21", 23);
    let dante = at("Dante70", "10.77.7.21", 24);
    let lease = at("Dante70", "10.77.9.50", 23);
    let peer: SocketAddr = "10.77.8.5:50000".parse().unwrap();
    let on = |ip: &str| -> SocketAddr { format!("{ip}:8920").parse().unwrap() };
    let g = DanteGuard::default();
    g.configure(vec![], vec![dest(Some("Dante70"), "")]);
    g.observe(|| Ok(vec![lan.clone(), dante.clone()])).unwrap();
    let v = g.observe(|| Ok(vec![lan.clone(), lease.clone()])).unwrap();
    assert_eq!(shown(&v.refused), ["10.77.7.0/24", "10.77.9.50/32"]);
    assert!(!g.refuse(Side::Http, Ok(on("10.77.9.21")), peer));
    assert!(g.refuse(Side::Http, Ok(on("10.77.9.50")), peer));
    // The lease is gone: its address with it, the Dante subnet stays.
    let v = g.observe(|| Ok(vec![lan.clone()])).unwrap();
    assert_eq!(shown(&v.refused), ["10.77.7.0/24"]);
    // The lease came while the LAN adapter had none (nobody shares it yet);
    // the LAN is back: its subnet is dropped, with the lease or without.
    for with_lease in [true, false] {
        let g = DanteGuard::default();
        g.configure(vec![], vec![dest(Some("Dante70"), "10.77.9.50")]);
        g.observe(|| Ok(vec![lease.clone()])).unwrap();
        let mut pc = vec![lan.clone()];
        pc.extend(with_lease.then(|| lease.clone()));
        let v = g.observe(|| Ok(pc.clone())).unwrap();
        assert_eq!(shown(&v.refused), ["10.77.9.50/32"], "{with_lease}");
        assert!(!g.refuse(Side::Http, Ok(on("10.77.9.21")), peer));
    }
}

/// Review of #382: the LAN adapter's own name typed by mistake, on a PC whose
/// other adapter is on the LAN too: that one still serves the dashboard.
#[test]
fn the_lan_adapters_name_leaves_the_other_lan_address_served() {
    let g = DanteGuard::default();
    g.configure(vec![], vec![dest(Some("Ethernet 4"), "")]);
    let v = g
        .observe(|| {
            Ok(vec![
                at("Ethernet 4", "10.77.9.21", 23),
                at("Wi-Fi", "10.77.9.60", 23),
            ])
        })
        .unwrap();
    assert_eq!(shown(&v.refused), ["10.77.9.21/32"]);
}

/// Second review of #382: the adapter renamed in Windows ("Dante70" ->
/// "Dante 70") while it holds its address, with no address or a stale one in
/// the entry. It is the same card: its subnet stays refused.
#[test]
fn a_renamed_adapter_stays_refused() {
    let lan = at("Ethernet 4", "10.77.9.21", 23);
    let peer: SocketAddr = "10.77.7.5:50000".parse().unwrap();
    for typed in ["", "10.77.7.107", "10.77.7.21"] {
        let g = DanteGuard::default();
        g.configure(vec![], vec![dest(Some("Dante70"), typed)]);
        g.observe(|| Ok(vec![lan.clone(), at("Dante70", "10.77.7.21", 24)]))
            .unwrap();
        // Renamed; read again; its lease renewed to another address; away and
        // back: the same card in the same subnet all along.
        for card in [
            Some("10.77.7.21"),
            Some("10.77.7.21"),
            Some("10.77.7.22"),
            None,
            Some("10.77.7.22"),
        ] {
            let mut pc = vec![lan.clone()];
            pc.extend(card.map(|ip| at("Dante 70", ip, 24)));
            let v = g.observe(|| Ok(pc.clone())).unwrap();
            assert_eq!(shown(&v.refused), ["10.77.7.0/24"], "{typed:?} {card:?}");
            assert!(v.known);
        }
        assert!(g.refuse(Side::Http, Ok("10.77.7.22:8920".parse().unwrap()), peer));
        assert!(!g.refuse(Side::Http, Ok("10.77.9.21:8920".parse().unwrap()), peer));
    }
}

/// The Dante address moved to the LAN's own adapter (the VLAN adapter was
/// deleted): its subnet stays refused, the LAN beside it is served.
#[test]
fn a_dante_address_moved_to_the_lan_adapter_refuses_its_own_subnet_alone() {
    let lan = at("Ethernet 4", "10.77.9.21", 23);
    let g = DanteGuard::default();
    g.configure(vec![], vec![dest(Some("Dante70"), "")]);
    g.observe(|| Ok(vec![lan.clone(), at("Dante70", "10.77.7.21", 24)]))
        .unwrap();
    let v = g
        .observe(|| Ok(vec![lan.clone(), at("Ethernet 4", "10.77.7.21", 24)]))
        .unwrap();
    assert_eq!(shown(&v.refused), ["10.77.7.0/24"]);
}

/// Windows keeps an adapter's index through a rename: the renamed adapter
/// is followed like the named one, into another network and onto the LAN.
#[test]
fn a_renamed_adapter_is_followed_by_its_index() {
    let with = |index: u32, i: Iface| Iface {
        index: Some(index),
        ..i
    };
    let lan = with(4, at("Ethernet 4", "10.77.9.21", 23));
    let g = DanteGuard::default();
    g.configure(vec![], vec![dest(Some("Dante70"), "")]);
    let see = |card: Option<Iface>| {
        let mut pc = vec![lan.clone()];
        pc.extend(card);
        let v = g.observe(|| Ok(pc)).unwrap();
        (shown(&v.refused), v.known)
    };
    let set = |nets: &[&str]| (nets.iter().map(|n| n.to_string()).collect::<Vec<_>>(), true);
    see(Some(with(7, at("Dante70", "10.77.7.21", 24))));
    // Renamed and renumbered between two reads.
    let new = |ip: &str, prefix| Some(with(7, at("Dante 70", ip, prefix)));
    assert_eq!(see(new("10.88.7.21", 24)), set(&["10.88.7.0/24"]));
    assert_eq!(see(None), set(&["10.88.7.0/24"]));
    assert_eq!(see(new("10.89.7.21", 24)), set(&["10.89.7.0/24"]));
    // A lease of the LAN on it: that address alone.
    assert_eq!(
        see(new("10.77.9.50", 23)),
        set(&["10.89.7.0/24", "10.77.9.50/32"])
    );
    // Another adapter is not it, and the name counts again once it is back.
    let other = with(9, at("Wi-Fi", "10.90.0.5", 24));
    assert_eq!(see(Some(other)), set(&["10.89.7.0/24"]));
    let back = with(12, at("Dante70", "10.77.7.21", 24));
    assert_eq!(see(Some(back)), set(&["10.77.7.0/24"]));
}

/// Renamed while SongPlayer did not run: nothing says which adapter is
/// Dante's, and Windows knows none of that name. Only the default route's
/// address is the LAN's for sure; every other one is refused by itself.
#[test]
fn at_a_start_an_unknown_name_leaves_only_the_default_routes_address() {
    let pc = vec![
        at("Ethernet 4", "10.77.9.21", 23),
        at("Dante 70", "10.77.7.21", 24),
        at("Loopback", "127.0.0.1", 8),
    ];
    let route = Some("10.77.9.21".parse().unwrap());
    let see = |typed: &str, exists: Option<bool>, route| {
        let g = DanteGuard::default();
        g.configure(vec![], vec![dest(Some("Dante70"), typed)]);
        let v = g
            .observe_with(|| Ok(pc.clone()), |_| exists, || route)
            .unwrap();
        assert!(!v.known);
        shown(&v.refused)
    };
    assert_eq!(see("", Some(false), route), ["10.77.7.21/32"]);
    assert_eq!(
        see("10.77.7.107", Some(false), route),
        ["10.77.7.107/32", "10.77.7.21/32"]
    );
    assert_eq!(
        see("10.77.7.21", Some(false), route),
        ["10.77.7.0/24", "10.77.7.21/32"]
    );
    assert_eq!(
        see("", Some(false), None),
        ["10.77.9.21/32", "10.77.7.21/32"],
        "no default route: no address is the LAN's for sure"
    );
    // The adapter is there with no address yet, or Windows was not asked.
    assert!(see("", Some(true), route).is_empty());
    assert!(see("", None, route).is_empty());
}

/// Windows is asked only while a named adapter is unknown, never at every
/// read, and a name it lost later keeps its subnet without asking.
#[test]
fn a_known_adapter_asks_windows_nothing() {
    let g = DanteGuard::default();
    g.configure(vec![], vec![dest(Some("Dante70"), "")]);
    let asked = AtomicUsize::new(0);
    let see = |pc: Vec<Iface>| {
        let exists = |_: &str| {
            asked.fetch_add(1, Ordering::SeqCst);
            Some(false)
        };
        g.observe_with(|| Ok(pc), exists, || None).unwrap()
    };
    see(vec![at("Dante70", "10.77.7.21", 24)]);
    let v = see(vec![at("Ethernet 4", "10.77.9.21", 23)]);
    assert_eq!(shown(&v.refused), ["10.77.7.0/24"]);
    // Listed with no address of its own yet: it exists.
    let g2 = DanteGuard::default();
    g2.configure(vec![], vec![dest(Some("Dante70"), "")]);
    let apipa = vec![at("Dante70", "169.254.3.4", 16)];
    let never = |_: &str| -> Option<bool> { panic!("asked") };
    g2.observe_with(|| Ok(apipa), never, || None).unwrap();
    assert_eq!(asked.load(Ordering::SeqCst), 0);
}

// --- Review of #382: accept, start and log -----------------------------------

/// A named adapter's new address is refused from its first connection on: an
/// address the last read does not hold is read again before it is judged,
/// and no other connection reads anything.
#[tokio::test]
async fn a_connection_on_an_unlisted_address_is_judged_by_a_new_read() {
    let lan = at("Ethernet 4", "10.77.9.21", 23);
    let new = at("Dante70", "10.88.7.21", 24);
    let peer: SocketAddr = "10.88.7.5:50000".parse().unwrap();
    let on = |ip: &str| -> SocketAddr { format!("{ip}:8920").parse().unwrap() };
    let g = Arc::new(DanteGuard::default());
    g.configure(vec![], vec![dest(Some("Dante70"), "")]);
    g.observe(|| Ok(vec![lan.clone()])).unwrap();
    let reads = Arc::new(AtomicUsize::new(0));
    let read = || {
        let (reads, list) = (Arc::clone(&reads), vec![lan.clone(), new.clone()]);
        move || {
            reads.fetch_add(1, Ordering::SeqCst);
            Ok(list)
        }
    };
    for _ in 0..3 {
        let local = Ok(on("10.77.9.21"));
        assert!(!g.judge(Side::Http, local, peer, read()).await);
    }
    let mapped = Ok("[::ffff:10.77.9.21]:8920".parse().unwrap());
    assert!(!g.judge(Side::Http, mapped, peer, read()).await);
    assert_eq!(reads.load(Ordering::SeqCst), 0, "a listed address");
    let local = Ok(on("10.88.7.21"));
    assert!(g.judge(Side::Http, local, peer, read()).await);
    assert_eq!(reads.load(Ordering::SeqCst), 1);
    // An address no read lists: one read per 100 ms, however many come.
    let burst = std::time::Instant::now();
    for _ in 0..50 {
        let local = Ok(on("172.16.0.9"));
        assert!(!g.judge(Side::Http, local, peer, read()).await);
    }
    let most = 2 + burst.elapsed().as_millis() as usize / 100;
    assert!(reads.load(Ordering::SeqCst) <= most + 1, "{reads:?} {most}");
}

/// A read that hangs holds a connection up for a second at most.
#[tokio::test]
async fn a_hanging_read_does_not_hold_the_listener() {
    let g = Arc::new(DanteGuard::default());
    let (release, hang) = std::sync::mpsc::channel::<()>();
    let peer: SocketAddr = "10.88.7.5:50000".parse().unwrap();
    let local = Ok("10.88.7.21:8920".parse().unwrap());
    let read = move || {
        let _ = hang.recv_timeout(TIMEOUT);
        Ok(vec![])
    };
    let judged = g.judge(Side::Http, local, peer, read);
    let served = tokio::time::timeout(TIMEOUT / 2, judged).await;
    drop(release);
    assert!(!served.expect("bounded"));
}

/// From the start until the outputs were read, the Dante card is unknown:
/// only this PC itself and the default route's address are served.
#[test]
fn before_the_first_judgement_only_the_lan_is_served() {
    let peer: SocketAddr = "10.77.7.5:50000".parse().unwrap();
    let route = Some("10.77.9.21".parse().unwrap());
    let g = DanteGuard::default();
    let refused = |local: &str, route| {
        let local: SocketAddr = local.parse().unwrap();
        g.refuse_with(Side::Http, Ok(local), peer, || route)
    };
    assert!(!refused("10.77.7.21:8920", route), "no guard task: serves");
    g.expect_outputs();
    assert!(refused("10.77.7.21:8920", route));
    assert!(refused("10.77.9.21:8920", None));
    assert!(!refused("10.77.9.21:8920", route));
    assert!(!refused("[::ffff:10.77.9.21]:8920", route));
    assert!(!refused("127.0.0.1:8920", None));
    // The addresses alone, and the outputs alone, decide nothing yet.
    let pc = vec![at("Dante70", "10.77.7.21", 24)];
    g.observe(|| Ok(pc.clone())).unwrap();
    assert!(refused("10.77.7.21:8920", route));
    g.configure(vec![], vec![]);
    assert!(refused("10.77.7.21:8920", route));
    g.observe(|| Ok(pc)).unwrap();
    assert!(!refused("10.77.7.21:8920", route), "no Dante output");
}

#[test]
fn the_outputs_are_read_every_pass_until_they_were_read_once() {
    let due: Vec<u32> = (1..=20).filter(|&p| super::outputs_due(p, true)).collect();
    assert_eq!(due, [10, 20]);
    assert!((1..=20).all(|p| super::outputs_due(p, false)));
    let g = DanteGuard::default();
    assert!(!g.configured());
    g.configure(vec![], vec![]);
    assert!(g.configured());
}

#[tokio::test(start_paused = true)]
async fn the_start_waits_for_the_first_pass_for_5_s_at_most() {
    let (done, first) = tokio::sync::oneshot::channel();
    done.send(()).unwrap();
    assert!(super::first_pass_done(first).await);
    let (_never, first) = tokio::sync::oneshot::channel();
    let since = tokio::time::Instant::now();
    assert!(!super::first_pass_done(first).await);
    assert_eq!(since.elapsed(), Duration::from_secs(5));
    let (lost, first) = tokio::sync::oneshot::channel::<()>();
    drop(lost);
    assert!(!super::first_pass_done(first).await, "the task ended");
}

/// The Dante output's thread reads the guard at every poll: no line is
/// written while the lock is held.
#[test]
fn the_guard_logs_after_it_gave_its_lock_back() {
    #[derive(Clone)]
    struct Probe(Arc<DanteGuard>, Arc<AtomicUsize>);
    impl std::io::Write for Probe {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            if self.0.set.try_read().is_ok() {
                self.1.fetch_add(1, Ordering::SeqCst);
            }
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let g = Arc::new(DanteGuard::default());
    g.configure(vec![], vec![dest(Some("Dante70"), "")]);
    let probe = Probe(Arc::clone(&g), Arc::default());
    let free = Arc::clone(&probe.1);
    // A second dispatcher keeps the callsite asked (`test_log::capturing`).
    let _other = crate::test_log::capturing(&crate::test_log::Captured::default());
    let sub = tracing_subscriber::fmt()
        .with_writer(move || probe.clone())
        .finish();
    tracing::subscriber::with_default(sub, || {
        g.observe(|| Ok(vec![at("Dante70", "10.77.7.21", 24)]))
            .unwrap();
    });
    assert_eq!(free.load(Ordering::SeqCst), 1, "one line, the lock free");
}

// --- Second review of #382: one listing at a time, one warning a spell -------

/// A read the test holds: it says that it started, then waits to be let go.
fn held_read(
    list: Vec<Iface>,
) -> (
    impl FnOnce() -> std::io::Result<Vec<Iface>> + Send + 'static,
    std::sync::mpsc::Receiver<()>,
    std::sync::mpsc::Sender<()>,
) {
    let (started, starts) = std::sync::mpsc::channel();
    let (release, hang) = std::sync::mpsc::channel::<()>();
    let read = move || {
        started.send(()).unwrap();
        let _ = hang.recv_timeout(TIMEOUT);
        Ok(list)
    };
    (read, starts, release)
}

/// While one listing of the addresses runs, another reader takes the last
/// reading at once and starts none of its own.
#[test]
fn a_second_reader_takes_the_last_reading_while_one_lists() {
    let g = Arc::new(DanteGuard::default());
    g.configure(vec![], vec![dest(Some("Dante70"), "")]);
    let never = || -> std::io::Result<Vec<Iface>> { panic!("a second listing") };
    let (read, starts, release) = held_read(vec![at("Dante70", "10.88.7.21", 24)]);
    let run = |read| {
        let g = Arc::clone(&g);
        std::thread::spawn(move || drop(g.observe(read).unwrap()))
    };
    let first = run(read);
    starts.recv_timeout(TIMEOUT).unwrap();
    assert!(g.observe(never).is_err(), "no reading yet");
    release.send(()).unwrap();
    first.join().unwrap();

    let (read, starts, release) = held_read(vec![at("Dante70", "10.89.7.21", 24)]);
    let second = run(read);
    starts.recv_timeout(TIMEOUT).unwrap();
    let v = g.observe(never).unwrap();
    assert_eq!(shown(&v.refused), ["10.88.7.0/24"]);
    assert_eq!(v.adapters[0].ip.to_string(), "10.88.7.21");
    assert!(v.known);
    release.send(()).unwrap();
    second.join().unwrap();
    let v = g.observe(|| Ok(vec![])).unwrap();
    assert_eq!(shown(&v.refused), ["10.89.7.0/24"], "listing again");
}

/// A listing that panicked blocks no later one.
#[test]
fn a_listing_that_panicked_is_over() {
    let g = DanteGuard::default();
    let read = || -> std::io::Result<Vec<Iface>> { panic!("the listing died") };
    let died = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| g.observe(read)));
    assert!(died.is_err());
    assert!(g.observe(|| Ok(vec![])).is_ok());
}

/// A connection on a new address that comes while a listing runs waits for
/// that one, then for its own when the address is still unlisted.
#[tokio::test]
async fn a_connection_waits_for_the_listing_in_flight() {
    let peer: SocketAddr = "10.88.7.5:50000".parse().unwrap();
    let on: SocketAddr = "10.88.7.21:8920".parse().unwrap();
    let dante = vec![at("Dante70", "10.88.7.21", 24)];
    for listed_by_the_first in [true, false] {
        let g = Arc::new(DanteGuard::default());
        g.configure(vec![], vec![dest(Some("Dante70"), "")]);
        g.observe(|| Ok(vec![])).unwrap();
        let first = if listed_by_the_first {
            dante.clone()
        } else {
            vec![]
        };
        let (read, starts, release) = held_read(first);
        let other = Arc::clone(&g);
        let busy = std::thread::spawn(move || drop(other.observe(read).unwrap()));
        starts.recv_timeout(TIMEOUT).unwrap();
        let reads = Arc::new(AtomicUsize::new(0));
        let own = {
            let (reads, list) = (Arc::clone(&reads), dante.clone());
            move || {
                reads.fetch_add(1, Ordering::SeqCst);
                Ok(list)
            }
        };
        let (refused, ()) = tokio::join!(g.judge(Side::Http, Ok(on), peer, own), async {
            tokio::task::yield_now().await;
            assert_eq!(reads.load(Ordering::SeqCst), 0);
            release.send(()).unwrap();
        });
        assert!(refused, "{listed_by_the_first}");
        let own_reads = usize::from(!listed_by_the_first);
        assert_eq!(reads.load(Ordering::SeqCst), own_reads);
        busy.join().unwrap();
    }
}

/// A hung listing: one connection waits a second for it, the next ones not at
/// all, none starts another; one WARN for the spell, one INFO at its end.
#[tokio::test]
async fn a_hung_listing_costs_one_wait_one_thread_and_one_warning() {
    let cap = crate::test_log::Captured::default();
    let _on = tracing::subscriber::set_default(crate::test_log::capturing(&cap));
    let peer: SocketAddr = "10.88.7.5:50000".parse().unwrap();
    let on: SocketAddr = "10.88.7.21:8920".parse().unwrap();
    let g = Arc::new(DanteGuard::default());
    let (read, _starts, release) = held_read(vec![]);
    g.judge(Side::Http, Ok(on), peer, read).await;
    let since = std::time::Instant::now();
    let reads = Arc::new(AtomicUsize::new(0));
    for _ in 0..5 {
        // Over the 100 ms between two reads, so only the hung one is why.
        tokio::time::sleep(Duration::from_millis(110)).await;
        let reads = Arc::clone(&reads);
        let read = move || {
            reads.fetch_add(1, Ordering::SeqCst);
            Ok(vec![])
        };
        g.judge(Side::Http, Ok(on), peer, read).await;
    }
    assert!(since.elapsed() < Duration::from_secs(3), "no second wait");
    assert_eq!(reads.load(Ordering::SeqCst), 0, "one listing in flight");
    let warned = || cap.lines_with(" WARN ").len();
    assert_eq!(warned(), 1, "{}", cap.text());
    release.send(()).unwrap();
    // Until a read of our own runs, the hung one is not over.
    let until = std::time::Instant::now() + TIMEOUT;
    let mut listed = false;
    while !listed {
        assert!(std::time::Instant::now() < until);
        tokio::time::sleep(Duration::from_millis(5)).await;
        let read = || {
            listed = true;
            Ok(vec![])
        };
        let _ = g.observe(read);
    }
    // Reads that fail: a spell of their own, told once, and its end once.
    let failing = || Err(std::io::Error::other("no list"));
    for _ in 0..3 {
        assert!(g.observe(failing).is_err());
    }
    assert_eq!(warned(), 2, "{}", cap.text());
    g.observe(|| Ok(vec![])).unwrap();
    g.observe(|| Ok(vec![])).unwrap();
    let ends = cap.lines_with("can be listed again").len();
    // The hung read ended on another thread, whose lines are not captured.
    assert_eq!(ends, 1, "{}", cap.text());
}
