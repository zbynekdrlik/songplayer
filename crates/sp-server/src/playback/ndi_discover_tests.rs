//! #305 item 3: the discoverability decisions (`ndi_discover.rs`) — the
//! expected name, the Dante check, which listing counts, the state machine
//! with its grace and its loss after three reads, and one read through the
//! mock finder. #357: a listing at a Dante address is a fault
//! (`on_dante_network`), never `discoverable`.

use sp_ndi::FoundSource;
use sp_ndi::test_util::MockNdiSourceFinder;

use super::{
    At, DISCOVER_GRACE_MS, DISCOVER_LOST_READS, DISCOVER_STALE_MS, DISCOVER_WAIT_MS, DiscoverLog,
    DiscoverState, DiscoverStatus, Discovery, NOT_DISCOVERABLE_REASON, NdiDiscover,
    ON_DANTE_REASON, Sighting, expected_name, on_dante, sighting,
};
use crate::dante_guard::Cidr;

const NAME: &str = "RESOLUME-SNV (SP-program)";

fn src(name: &str, url: &str) -> FoundSource {
    FoundSource {
        name: name.into(),
        url: url.into(),
    }
}

fn dante() -> Vec<Cidr> {
    vec![Cidr::parse("10.77.7.0/24").unwrap()]
}

fn seen(address: &str) -> Option<Sighting> {
    Some(Sighting {
        address: address.into(),
        on_dante: false,
    })
}

/// #357: a listing at a Dante address.
fn seen_on_dante(address: &str) -> Option<Sighting> {
    Some(Sighting {
        address: address.into(),
        on_dante: true,
    })
}

/// UTC sits this far from the monotonic clock, so a test sees which clock a
/// value came from.
const UTC: i64 = 1_700_000_000_000;

fn at(t: i64) -> At {
    At {
        mono_ms: t,
        utc_ms: UTC + t,
    }
}

fn begun(t: i64) -> Discovery {
    let mut d = Discovery::default();
    d.begin(NAME.into(), at(t));
    d
}

#[test]
fn the_expected_name_is_the_machine_then_sp_program_in_parentheses() {
    assert_eq!(
        expected_name(Some("RESOLUME-PP")).as_deref(),
        Some("RESOLUME-PP (SP-program)")
    );
    assert_eq!(
        expected_name(Some("  RESOLUME-SNV \n")).as_deref(),
        Some(NAME)
    );
    assert_eq!(expected_name(Some("   ")), None);
    assert_eq!(expected_name(None), None);
}

#[test]
fn a_dante_address_is_one_inside_a_dante_subnet() {
    assert!(on_dante("10.77.7.107:5961", &dante()));
    assert!(on_dante("10.77.7.107", &dante()), "no port");
    assert!(!on_dante("10.77.9.201:5961", &dante()));
    assert!(!on_dante("10.77.7.107:5961", &[]), "no Dante subnet known");
    assert!(!on_dante("", &dante()));
    assert!(!on_dante("host.local:5961", &dante()));
    // An IPv6 URL is unbracketed (an IPv4-mapped one is its IPv4 address).
    assert!(on_dante("[::ffff:10.77.7.107]:5961", &dante()));
    assert!(!on_dante("[fe80::1]:5961", &dante()));
}

#[test]
fn only_the_expected_name_counts_whatever_its_case() {
    let sources = [
        src("RESOLUME-SNV (SP-programX)", "10.77.9.201:5962"),
        src("OTHER (SP-program)", "10.77.9.5:5961"),
        src(" resolume-snv (sp-program) ", "10.77.9.201:5961"),
    ];
    assert_eq!(sighting(&sources, NAME, &dante()), seen("10.77.9.201:5961"));
    assert_eq!(sighting(&sources[..2], NAME, &dante()), None);
    assert_eq!(sighting(&[], NAME, &dante()), None);
}

/// #357: any listing of the expected name at a Dante address is the one
/// reported, whatever else is listed (the SDK lists one URL per name, so
/// several matches are not expected; a Dante one is never hidden).
#[test]
fn any_dante_listing_is_the_one_reported() {
    let dante_entry = src(NAME, "10.77.7.107:5961");
    let lan = src(NAME, "10.77.9.201:5961");
    let lan2 = src(NAME, "10.77.9.202:5961");
    assert_eq!(
        sighting(
            &[lan.clone(), dante_entry.clone(), lan2.clone()],
            NAME,
            &dante()
        ),
        seen_on_dante("10.77.7.107:5961"),
        "a Dante entry after a LAN one"
    );
    assert_eq!(
        sighting(&[dante_entry.clone(), lan.clone()], NAME, &dante()),
        seen_on_dante("10.77.7.107:5961"),
        "a Dante entry first"
    );
    assert_eq!(
        sighting(&[lan2, lan], NAME, &dante()),
        seen("10.77.9.202:5961"),
        "no Dante entry: the first of two LAN entries"
    );
    let second_dante = src(NAME, "10.77.7.108:5961");
    assert_eq!(
        sighting(&[dante_entry.clone(), second_dante], NAME, &dante()),
        seen_on_dante("10.77.7.107:5961"),
        "only Dante listings: the first"
    );
    assert_eq!(
        sighting(&[dante_entry], NAME, &[]),
        seen("10.77.7.107:5961"),
        "no Dante subnet known: nothing is judged as Dante"
    );
}

#[test]
fn nothing_is_judged_before_the_check_began() {
    let mut d = Discovery::default();
    assert_eq!(d.observe(None, at(100_000)), DiscoverLog::Nothing);
    assert_eq!(d.observe(seen("a:1"), at(100_000)), DiscoverLog::Nothing);
    assert_eq!(
        d.status_at(10_000_000),
        DiscoverStatus::default(),
        "never stale"
    );
}

#[test]
fn begin_starts_the_check_and_forgets_an_earlier_state() {
    let mut d = Discovery::default();
    d.unavailable("x", at(5));
    d.begin(NAME.into(), at(1_000));
    let s = d.status_at(1_000);
    assert_eq!(s.state, DiscoverState::Starting);
    assert_eq!(s.since_ms, Some(UTC + 1_000));
    assert_eq!(s.expected.as_deref(), Some(NAME));
    assert_eq!(s.reason, None);
    assert_eq!(d.expected().as_deref(), Some(NAME));
}

#[test]
fn a_source_not_seen_inside_the_grace_is_not_judged() {
    assert_eq!(DISCOVER_GRACE_MS, 30_000);
    assert_eq!(DISCOVER_LOST_READS, 3);
    let mut d = begun(1_000);
    for t in [2_000, 3_000, 4_000, 30_999] {
        assert_eq!(d.observe(None, at(t)), DiscoverLog::Nothing, "t={t}");
    }
    let s = d.status_at(30_999);
    assert_eq!(s.state, DiscoverState::Starting);
    assert_eq!((s.reads, s.misses), (4, 4));
    assert_eq!(s.read_at_ms, Some(UTC + 30_999));
    // The grace ends 30 s after the start, inclusive.
    assert_eq!(d.observe(None, at(31_000)), DiscoverLog::Lost);
    let s = d.status_at(31_000);
    assert_eq!(s.state, DiscoverState::NotDiscoverable);
    assert_eq!(s.since_ms, Some(UTC + 31_000));
    assert_eq!(s.degraded_reason(), Some(NOT_DISCOVERABLE_REASON));
    assert_eq!(s.seen_at_ms, None);
    // One WARN per loss.
    assert_eq!(d.observe(None, at(41_000)), DiscoverLog::Nothing);
    let s = d.status_at(41_000);
    assert_eq!((s.since_ms, s.misses), (Some(UTC + 31_000), 6));
}

#[test]
fn the_grace_runs_on_the_monotonic_clock_not_the_date() {
    let mut d = begun(1_000);
    // A date step of +1 h moves UTC only: the grace is still on.
    let stepped = |t: i64| At {
        mono_ms: t,
        utc_ms: UTC + t + 3_600_000,
    };
    for t in [2_000, 3_000, 4_000] {
        assert_eq!(d.observe(None, stepped(t)), DiscoverLog::Nothing);
    }
    assert_eq!(d.status_at(4_000).state, DiscoverState::Starting);
    assert_eq!(d.status_at(4_000).read_at_ms, Some(UTC + 4_000 + 3_600_000));
}

#[test]
fn a_loss_takes_three_reads_in_a_row_past_the_grace() {
    let mut d = begun(0);
    assert_eq!(
        d.observe(seen("10.0.0.1:5961"), at(10_000)),
        DiscoverLog::FirstSeen
    );
    let s = d.status_at(10_000);
    assert_eq!(s.state, DiscoverState::Discoverable);
    assert_eq!(
        (s.since_ms, s.seen_at_ms),
        (Some(UTC + 10_000), Some(UTC + 10_000))
    );
    assert_eq!(s.degraded_reason(), None);
    assert_eq!(d.observe(None, at(40_000)), DiscoverLog::Nothing);
    assert_eq!(d.observe(None, at(50_000)), DiscoverLog::Nothing);
    assert_eq!(
        d.status_at(50_000).state,
        DiscoverState::Discoverable,
        "two misses"
    );
    // A sighting resets the run.
    assert_eq!(
        d.observe(seen("10.0.0.1:5961"), at(60_000)),
        DiscoverLog::Nothing
    );
    let s = d.status_at(60_000);
    assert_eq!(
        (s.misses, s.since_ms, s.seen_at_ms),
        (0, Some(UTC + 10_000), Some(UTC + 60_000))
    );
    for t in [70_000, 80_000] {
        assert_eq!(d.observe(None, at(t)), DiscoverLog::Nothing);
    }
    assert_eq!(d.observe(None, at(90_000)), DiscoverLog::Lost);
    let s = d.status_at(90_000);
    assert_eq!(s.state, DiscoverState::NotDiscoverable);
    assert_eq!(
        (s.since_ms, s.seen_at_ms),
        (Some(UTC + 90_000), Some(UTC + 60_000))
    );
    assert_eq!(
        s.address.as_deref(),
        Some("10.0.0.1:5961"),
        "the last address kept"
    );
}

#[test]
fn a_return_is_logged_once_with_its_new_address() {
    let mut d = begun(0);
    for t in [10_000, 20_000, 30_000] {
        d.observe(None, at(t));
    }
    assert_eq!(d.status_at(30_000).state, DiscoverState::NotDiscoverable);
    assert_eq!(
        d.observe(seen("10.77.9.201:5961"), at(40_000)),
        DiscoverLog::Back
    );
    let s = d.status_at(40_000);
    assert_eq!(s.state, DiscoverState::Discoverable);
    assert_eq!(
        (s.since_ms, s.seen_at_ms, s.misses),
        (Some(UTC + 40_000), Some(UTC + 40_000), 0)
    );
    assert_eq!(s.address.as_deref(), Some("10.77.9.201:5961"));
    assert!(!s.on_dante);
    assert_eq!(s.reads, 4);
    // #357: the latest listing is reported, and at a Dante address it is
    // the fault.
    assert_eq!(
        d.observe(seen_on_dante("10.77.7.107:5961"), at(50_000)),
        DiscoverLog::OnDante
    );
    let s = d.status_at(50_000);
    assert!(s.on_dante, "the latest listing is reported");
    assert_eq!(s.state, DiscoverState::OnDanteNetwork);
    assert_eq!(s.address.as_deref(), Some("10.77.7.107:5961"));
}

/// #357: a return after a loss that lands on a Dante address is the fault
/// (one WARN), never a return.
#[test]
fn a_return_on_the_dante_network_is_the_fault_not_a_return() {
    let mut d = begun(0);
    for t in [10_000, 20_000, 30_000] {
        d.observe(None, at(t));
    }
    assert_eq!(d.status_at(30_000).state, DiscoverState::NotDiscoverable);
    assert_eq!(
        d.observe(seen_on_dante("10.77.7.107:5961"), at(40_000)),
        DiscoverLog::OnDante
    );
    let s = d.status_at(40_000);
    assert_eq!(s.state, DiscoverState::OnDanteNetwork);
    assert_eq!(s.degraded_reason(), Some(ON_DANTE_REASON));
    assert_eq!(
        (s.since_ms, s.seen_at_ms, s.misses),
        (Some(UTC + 40_000), Some(UTC + 40_000), 0)
    );
}

/// #357: a listing at a Dante address is a fault at once (no grace: a
/// listing is a fact), with one WARN, its own `degraded_reason`, and never
/// `discoverable`.
#[test]
fn a_dante_listing_is_a_fault_at_once_never_discoverable() {
    assert_eq!(ON_DANTE_REASON, "SP-program listed on the Dante network");
    let mut d = begun(1_000);
    assert_eq!(
        d.observe(seen_on_dante("10.77.7.107:5961"), at(2_000)),
        DiscoverLog::OnDante,
        "inside the grace"
    );
    let s = d.status_at(2_000);
    assert_eq!(s.state, DiscoverState::OnDanteNetwork);
    assert_eq!(s.degraded_reason(), Some(ON_DANTE_REASON));
    assert_eq!(
        (s.since_ms, s.seen_at_ms, s.read_at_ms),
        (Some(UTC + 2_000), Some(UTC + 2_000), Some(UTC + 2_000))
    );
    assert_eq!(s.address.as_deref(), Some("10.77.7.107:5961"));
    assert!(s.on_dante);
    assert_eq!((s.reads, s.misses), (1, 0));
    // One WARN per start: the next Dante listing says nothing.
    assert_eq!(
        d.observe(seen_on_dante("10.77.7.108:5961"), at(12_000)),
        DiscoverLog::Nothing
    );
    let s = d.status_at(12_000);
    assert_eq!(s.since_ms, Some(UTC + 2_000), "the state's start is kept");
    assert_eq!(s.seen_at_ms, Some(UTC + 12_000));
    assert_eq!(s.address.as_deref(), Some("10.77.7.108:5961"));
    // A stuck check reads stale, not the fault.
    let s = d.status_at(12_000 + DISCOVER_STALE_MS + 1);
    assert_eq!(s.state, DiscoverState::Stale);
    assert_eq!(s.degraded_reason(), None);
}

/// #357: a discoverable source that moves to a Dante address warns once;
/// the next LAN listing clears it with one INFO; a later Dante listing is a
/// new start.
#[test]
fn a_dante_listing_starts_with_a_warn_and_clears_with_an_info() {
    let mut d = begun(0);
    assert_eq!(
        d.observe(seen("10.77.9.201:5961"), at(10_000)),
        DiscoverLog::FirstSeen
    );
    assert_eq!(
        d.observe(seen_on_dante("10.77.7.107:5961"), at(20_000)),
        DiscoverLog::OnDante
    );
    assert_eq!(d.status_at(20_000).state, DiscoverState::OnDanteNetwork);
    assert_eq!(d.status_at(20_000).since_ms, Some(UTC + 20_000));
    assert_eq!(
        d.observe(seen("10.77.9.201:5961"), at(30_000)),
        DiscoverLog::OffDante
    );
    let s = d.status_at(30_000);
    assert_eq!(s.state, DiscoverState::Discoverable);
    assert_eq!(s.since_ms, Some(UTC + 30_000));
    assert_eq!(s.degraded_reason(), None);
    assert!(!s.on_dante);
    assert_eq!(
        d.observe(seen("10.77.9.201:5961"), at(40_000)),
        DiscoverLog::Nothing
    );
    assert_eq!(
        d.observe(seen_on_dante("10.77.7.107:5961"), at(50_000)),
        DiscoverLog::OnDante,
        "a new start, a new WARN"
    );
}

/// #357: a Dante listing that is gone keeps its verdict until the 3-read
/// loss past the grace (unchanged), which then reads not discoverable.
#[test]
fn a_dante_listing_lost_for_three_reads_is_not_discoverable() {
    let mut d = begun(0);
    assert_eq!(
        d.observe(seen_on_dante("10.77.7.107:5961"), at(10_000)),
        DiscoverLog::OnDante
    );
    for t in [40_000, 50_000] {
        assert_eq!(d.observe(None, at(t)), DiscoverLog::Nothing);
    }
    let s = d.status_at(50_000);
    assert_eq!(s.state, DiscoverState::OnDanteNetwork, "two misses");
    assert_eq!(s.misses, 2);
    assert_eq!(d.observe(None, at(60_000)), DiscoverLog::Lost);
    let s = d.status_at(60_000);
    assert_eq!(s.state, DiscoverState::NotDiscoverable);
    assert_eq!(s.degraded_reason(), Some(NOT_DISCOVERABLE_REASON));
    assert_eq!(s.since_ms, Some(UTC + 60_000));
}

#[test]
fn a_check_with_no_read_for_35_s_reads_stale() {
    assert_eq!(DISCOVER_STALE_MS, 35_000);
    let mut d = begun(1_000);
    // Before the first read the start counts.
    assert_eq!(d.status_at(36_000).state, DiscoverState::Starting);
    assert_eq!(d.status_at(36_001).state, DiscoverState::Stale);
    d.observe(seen("10.0.0.1:5961"), at(40_000));
    assert_eq!(d.status_at(75_000).state, DiscoverState::Discoverable);
    let s = d.status_at(75_001);
    assert_eq!(s.state, DiscoverState::Stale, "a stuck read");
    assert_eq!(s.degraded_reason(), None);
    assert_eq!(s.seen_at_ms, Some(UTC + 40_000), "the rest is kept");
    // The next read ends it.
    d.observe(seen("10.0.0.1:5961"), at(80_000));
    assert_eq!(d.status_at(80_000).state, DiscoverState::Discoverable);
}

#[test]
fn an_unavailable_check_judges_nothing_and_never_goes_stale() {
    let mut d = begun(0);
    d.unavailable("no NDI source finder (no NDI SDK)", at(7));
    let s = d.status_at(7);
    assert_eq!(s.state, DiscoverState::Unavailable);
    assert_eq!(s.since_ms, Some(UTC + 7));
    assert_eq!(
        s.reason.as_deref(),
        Some("no NDI source finder (no NDI SDK)")
    );
    assert_eq!(s.expected, None);
    assert_eq!(s.degraded_reason(), None);
    for t in [40_000, 50_000, 60_000] {
        assert_eq!(d.observe(None, at(t)), DiscoverLog::Nothing);
    }
    assert_eq!(d.status_at(60_000).reads, 0);
    assert_eq!(d.status_at(1_000_000).state, DiscoverState::Unavailable);
}

#[test]
fn the_state_serializes_in_snake_case() {
    let json = |state| serde_json::to_value(state).unwrap();
    assert_eq!(json(DiscoverState::Starting), "starting");
    assert_eq!(json(DiscoverState::Discoverable), "discoverable");
    assert_eq!(json(DiscoverState::OnDanteNetwork), "on_dante_network");
    assert_eq!(json(DiscoverState::NotDiscoverable), "not_discoverable");
    assert_eq!(json(DiscoverState::Unavailable), "unavailable");
    assert_eq!(json(DiscoverState::Stale), "stale");
}

#[test]
fn a_poll_reads_the_one_finder_and_judges_its_list() {
    let finder = MockNdiSourceFinder::default();
    let discover = NdiDiscover::default();
    let (log, status) = discover.poll(&finder, &dante(), || at(1_000));
    assert_eq!(log, DiscoverLog::Nothing);
    assert_eq!(status, DiscoverStatus::default());
    assert!(finder.polls().is_empty(), "no read before the check began");

    discover.begin(NAME.into(), at(1_000));
    finder.set_sources(vec![
        src("X (y)", "1.2.3.4:5"),
        src(NAME, "10.77.7.107:5961"),
    ]);
    let (log, status) = discover.poll(&finder, &dante(), || at(11_000));
    assert_eq!(
        log,
        DiscoverLog::OnDante,
        "#357: a Dante listing is the fault"
    );
    assert_eq!(status.state, DiscoverState::OnDanteNetwork);
    assert!(status.on_dante, "the Dante subnets are applied");
    assert_eq!(status, discover.status_at(11_000));
    assert_eq!(finder.polls(), vec![DISCOVER_WAIT_MS]);
    assert_eq!(DISCOVER_WAIT_MS, 1000);

    finder.set_sources(vec![]);
    for t in [21_000, 31_000] {
        assert_eq!(
            discover.poll(&finder, &dante(), || at(t)).0,
            DiscoverLog::Nothing
        );
    }
    let (log, status) = discover.poll(&finder, &dante(), || at(41_000));
    assert_eq!(log, DiscoverLog::Lost);
    assert_eq!(status.state, DiscoverState::NotDiscoverable);
    assert_eq!(finder.polls().len(), 4);
    // The status a poll answers is judged at its own instant: a read after
    // a long stall is fresh, never stale.
    let (_, status) = discover.poll(&finder, &dante(), || at(500_000));
    assert_eq!(status.state, DiscoverState::NotDiscoverable);

    discover.unavailable("gone", at(500_001));
    assert_eq!(
        discover.status_at(500_001).state,
        DiscoverState::Unavailable
    );
    assert_eq!(
        discover.poll(&finder, &dante(), || at(600_000)).0,
        DiscoverLog::Nothing
    );
    assert_eq!(finder.polls().len(), 5, "no read once unavailable");
    assert_eq!(
        discover.status_at(10_000_000).state,
        DiscoverState::Unavailable,
        "an unavailable check never reads stale, whatever it read before"
    );
}

/// #415: NDI is never received over the Dante network (the owner's ruling on
/// #357), so a source there is not offered.
#[test]
fn a_source_on_the_dante_network_is_not_offered() {
    let finder = MockNdiSourceFinder::default();
    let discover = NdiDiscover::default();
    assert!(!discover.is_own(""), "not begun");
    discover.begin(NAME.into(), at(0));
    finder.set_sources(vec![
        src(NAME, "10.77.9.201:5961"),
        src("A (x)", "10.77.7.30:5961"),
        src("B (y)", "10.77.9.30:5961"),
    ]);
    discover.poll(&finder, &dante(), || at(1));
    assert_eq!(discover.sources(), ["B (y)"]);
    assert!(discover.is_on_dante(" a (X)"));
    assert!(!discover.is_on_dante("B (y)") && !discover.is_on_dante("C (z)"));
    assert!(discover.is_own(&format!(" {} ", NAME.to_lowercase())));
    assert!(!discover.is_own("B (y)"));
    // It is listed on the ordinary network now.
    finder.set_sources(vec![src("A (x)", "10.77.9.31:5961")]);
    discover.poll(&finder, &dante(), || at(2));
    assert_eq!(discover.sources(), ["A (x)"]);
    assert!(!discover.is_on_dante("A (x)"));
}

// --- #357: the finder lets a left span go within one epoch check ------------

mod epoch_wait {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;

    use super::super::{DISCOVER_EPOCH_CHECK, DISCOVER_POLL, wait_poll_or_moved};

    #[tokio::test(start_paused = true)]
    async fn a_standing_epoch_waits_the_whole_poll() {
        let start = tokio::time::Instant::now();
        let moved = wait_poll_or_moved(&|| 2, 2, DISCOVER_POLL, DISCOVER_EPOCH_CHECK).await;
        assert!(!moved);
        assert_eq!(start.elapsed(), DISCOVER_POLL, "exactly the poll");
    }

    #[tokio::test(start_paused = true)]
    async fn a_moved_epoch_ends_the_wait_at_the_next_check() {
        let epoch = Arc::new(AtomicU64::new(2));
        let mover = epoch.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(1_100)).await;
            mover.store(3, Ordering::SeqCst);
        });
        let start = tokio::time::Instant::now();
        let read = epoch.clone();
        let moved = wait_poll_or_moved(
            &move || read.load(Ordering::SeqCst),
            2,
            DISCOVER_POLL,
            DISCOVER_EPOCH_CHECK,
        )
        .await;
        assert!(moved);
        assert_eq!(
            start.elapsed(),
            Duration::from_millis(1_250),
            "the first check after the move (checks at 0, 250, … ms)"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn an_epoch_moved_before_the_wait_ends_it_at_once() {
        let start = tokio::time::Instant::now();
        assert!(wait_poll_or_moved(&|| 4, 2, DISCOVER_POLL, DISCOVER_EPOCH_CHECK).await);
        assert_eq!(start.elapsed(), Duration::ZERO);
        assert_eq!(DISCOVER_EPOCH_CHECK, Duration::from_millis(250));
    }
}
