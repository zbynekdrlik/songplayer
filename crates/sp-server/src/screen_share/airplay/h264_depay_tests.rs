//! #364: RFC 6184 depacketization into Annex B access units.

use super::*;
use crate::screen_share::airplay::rtp::Packet;

fn pkt(seq: u16, ts: u32, marker: bool, payload: &[u8]) -> Packet<'_> {
    Packet {
        marker,
        payload_type: 96,
        seq,
        timestamp: ts,
        ssrc: 1,
        payload,
    }
}

fn annexb(nals: &[&[u8]]) -> Vec<u8> {
    let mut v = Vec::new();
    for n in nals {
        v.extend_from_slice(&[0, 0, 0, 1]);
        v.extend_from_slice(n);
    }
    v
}

const SPS: &[u8] = &[0x67, 0x42, 0x00, 0x28];
const PPS: &[u8] = &[0x68, 0xce, 0x3c, 0x80];
const IDR: &[u8] = &[0x65, 0x88, 0x84, 0x00, 0x11, 0x22];
const P_SLICE: &[u8] = &[0x41, 0x9a, 0x02, 0x03];

fn stap(nals: &[&[u8]]) -> Vec<u8> {
    let mut v = vec![0x78]; // F 0, NRI 3, type 24
    for n in nals {
        v.extend_from_slice(&(n.len() as u16).to_be_bytes());
        v.extend_from_slice(n);
    }
    v
}

/// FU-A fragments of one NAL, `size` body bytes each.
fn fu(nal: &[u8], size: usize) -> Vec<Vec<u8>> {
    let indicator = (nal[0] & 0xe0) | 28;
    let kind = nal[0] & 0x1f;
    let body = &nal[1..];
    let chunks: Vec<&[u8]> = body.chunks(size).collect();
    chunks
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let mut h = kind;
            if i == 0 {
                h |= 0x80;
            }
            if i == chunks.len() - 1 {
                h |= 0x40;
            }
            let mut v = vec![indicator, h];
            v.extend_from_slice(c);
            v
        })
        .collect()
}

#[test]
fn a_stap_and_a_fragmented_idr_make_one_key_unit() {
    let mut d = H264Depay::default();
    let mut out = Vec::new();
    let s = stap(&[SPS, PPS]);
    d.push(&pkt(1, 900, false, &s), &mut out);
    let frags = fu(IDR, 2);
    assert_eq!(frags.len(), 3);
    for (i, f) in frags.iter().enumerate() {
        d.push(&pkt(2 + i as u16, 900, i == 2, f), &mut out);
    }
    assert_eq!(
        out,
        vec![Unit {
            timestamp: 900,
            key: true,
            data: annexb(&[SPS, PPS, IDR]),
        }]
    );
    assert_eq!(d.counts.units, 1);
}

#[test]
fn a_new_timestamp_ends_a_unit_whose_marker_never_came() {
    let mut d = H264Depay::default();
    let mut out = Vec::new();
    d.push(&pkt(1, 100, false, P_SLICE), &mut out);
    assert!(out.is_empty());
    d.push(&pkt(2, 200, true, P_SLICE), &mut out);
    assert_eq!(out.len(), 2);
    assert_eq!(out[0].timestamp, 100);
    assert!(!out[0].key);
    assert_eq!(out[0].data, annexb(&[P_SLICE]));
    assert_eq!(out[1].timestamp, 200);
}

#[test]
fn a_lost_packet_drops_its_whole_unit_and_the_next_one_comes_through() {
    let mut d = H264Depay::default();
    let mut out = Vec::new();
    let frags = fu(IDR, 2);
    d.push(&pkt(10, 900, false, &frags[0]), &mut out);
    // frags[1] (seq 11) is lost
    d.push(&pkt(12, 900, true, &frags[2]), &mut out);
    assert!(out.is_empty(), "a unit with a hole is never handed on");
    d.push(&pkt(13, 1800, true, P_SLICE), &mut out);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].timestamp, 1800);
    assert_eq!(d.counts.lost, 1);
    assert_eq!(d.counts.broken, 1);
    assert_eq!(d.counts.units, 1);
}

#[test]
fn a_duplicate_or_reordered_packet_is_ignored() {
    let mut d = H264Depay::default();
    let mut out = Vec::new();
    d.push(&pkt(5, 100, true, P_SLICE), &mut out);
    d.push(&pkt(5, 100, true, P_SLICE), &mut out);
    d.push(&pkt(4, 100, true, P_SLICE), &mut out);
    assert_eq!(out.len(), 1);
    assert_eq!(d.counts.stale, 2);
}

#[test]
fn the_sequence_wraps_without_a_loss() {
    let mut d = H264Depay::default();
    let mut out = Vec::new();
    d.push(&pkt(0xffff, 100, true, P_SLICE), &mut out);
    d.push(&pkt(0, 200, true, P_SLICE), &mut out);
    assert_eq!(out.len(), 2);
    assert_eq!(d.counts.lost, 0);
}

#[test]
fn malformed_payloads_break_the_unit() {
    let cases: Vec<Vec<u8>> = vec![
        vec![],                       // empty
        vec![0x78],                   // a STAP-A with nothing in it
        vec![0x78, 0x00, 0x05, 0x41], // a STAP-A NAL longer than the packet
        vec![0x78, 0x00, 0x00],       // a zero-length NAL in a STAP-A
        vec![0x78, 0x00],             // a STAP-A size cut short
        vec![0x7c, 0x05],             // a FU-A with no body
        vec![0x7c, 0x05, 0x01],       // a FU-A middle with no start before it
        vec![0x79, 0x00, 0x01, 0x41], // STAP-B (not mode 1)
        vec![0x7d, 0x85, 0x01],       // FU-B
    ];
    for c in cases {
        let mut d = H264Depay::default();
        let mut out = Vec::new();
        d.push(&pkt(1, 100, true, &c), &mut out);
        assert!(out.is_empty(), "{c:02x?} must not make a unit");
        assert_eq!(d.counts.broken, 1, "{c:02x?}");
        // the next timestamp is whole again
        d.push(&pkt(2, 200, true, P_SLICE), &mut out);
        assert_eq!(out.len(), 1, "{c:02x?}");
    }
}

#[test]
fn a_fragment_left_open_at_the_marker_is_dropped() {
    let mut d = H264Depay::default();
    let mut out = Vec::new();
    let frags = fu(IDR, 2);
    d.push(&pkt(1, 900, true, &frags[0]), &mut out);
    assert!(out.is_empty());
    assert_eq!(d.counts.broken, 1);
}

#[test]
fn a_single_nal_inside_a_fragment_breaks_the_unit() {
    let mut d = H264Depay::default();
    let mut out = Vec::new();
    let frags = fu(IDR, 2);
    d.push(&pkt(1, 900, false, &frags[0]), &mut out);
    d.push(&pkt(2, 900, true, P_SLICE), &mut out);
    assert!(out.is_empty());
    assert_eq!(d.counts.broken, 1);
}

#[test]
fn a_new_fragment_start_inside_a_fragment_breaks_the_unit() {
    let mut d = H264Depay::default();
    let mut out = Vec::new();
    let frags = fu(IDR, 2);
    d.push(&pkt(1, 900, false, &frags[0]), &mut out);
    d.push(&pkt(2, 900, true, &frags[0]), &mut out);
    assert!(out.is_empty());
}

#[test]
fn a_unit_over_the_bound_is_dropped() {
    let mut d = H264Depay::default();
    let mut out = Vec::new();
    let mut big = vec![0x41];
    big.resize(MAX_UNIT_BYTES, 7);
    d.push(&pkt(1, 100, true, &big), &mut out);
    assert!(out.is_empty());
    assert_eq!(d.counts.broken, 1);
    let mut fits = vec![0x41];
    fits.resize(MAX_UNIT_BYTES - 4, 7);
    d.push(&pkt(2, 200, true, &fits), &mut out);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].data.len(), MAX_UNIT_BYTES);
}

fn pkt_of(ssrc: u32, seq: u16, ts: u32, marker: bool, payload: &[u8]) -> Packet<'_> {
    Packet {
        ssrc,
        ..pkt(seq, ts, marker, payload)
    }
}

#[test]
fn a_new_stream_starts_afresh_whatever_its_sequence() {
    let mut d = H264Depay::default();
    let mut out = Vec::new();
    d.push(&pkt_of(1, 40_000, 100, true, IDR), &mut out);
    // UxPlay's pipeline started again: a new SSRC, a random sequence "behind"
    d.push(&pkt_of(2, 5, 7, true, IDR), &mut out);
    d.push(&pkt_of(2, 6, 3007, true, P_SLICE), &mut out);
    assert_eq!(out.len(), 3);
    assert_eq!(d.counts.stale, 0);
    assert_eq!(d.counts.lost, 0);
}

#[test]
fn a_far_jump_of_the_sequence_is_a_restart_never_a_loss_or_stale() {
    let mut d = H264Depay::default();
    let mut out = Vec::new();
    d.push(&pkt(100, 0, true, IDR), &mut out);
    d.push(&pkt(30_000, 9000, true, IDR), &mut out);
    d.push(&pkt(10, 18000, true, IDR), &mut out);
    assert_eq!(out.len(), 3);
    assert_eq!((d.counts.lost, d.counts.stale), (0, 0));
    // a reorder just behind is still stale
    d.push(&pkt(9, 18000, true, IDR), &mut out);
    assert_eq!(d.counts.stale, 1);
}

#[test]
fn a_loss_at_a_unit_boundary_drops_the_new_unit() {
    let mut d = H264Depay::default();
    let mut out = Vec::new();
    d.push(&pkt(1, 100, true, IDR), &mut out);
    // seq 2 (the next unit's first packet, its SPS) is lost
    d.push(&pkt(3, 200, false, P_SLICE), &mut out);
    d.push(&pkt(4, 200, true, P_SLICE), &mut out);
    assert_eq!(out.len(), 1, "only the whole unit before the loss");
    assert_eq!(out[0].timestamp, 100);
    assert_eq!(d.counts.broken, 1);
    d.push(&pkt(5, 300, true, IDR), &mut out);
    assert_eq!(out.len(), 2);
}

#[test]
fn a_loss_after_an_unfinished_unit_drops_both_sides() {
    let mut d = H264Depay::default();
    let mut out = Vec::new();
    d.push(&pkt(1, 100, false, P_SLICE), &mut out);
    // seq 2 lost: the tail of 100 or the head of 200
    d.push(&pkt(3, 200, true, P_SLICE), &mut out);
    assert!(out.is_empty());
    assert_eq!(d.counts.broken, 2);
}

#[test]
fn a_unit_of_exactly_4_mib_is_kept_and_one_byte_more_is_dropped() {
    let mut d = H264Depay::default();
    let mut out = Vec::new();
    // one NAL behind its 4-byte start code: 4 194 304 bytes in all
    let mut nal = vec![0x41];
    nal.resize(4_194_300, 7);
    d.push(&pkt(1, 100, true, &nal), &mut out);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].data.len(), 4_194_304);
    nal.push(7);
    d.push(&pkt(2, 200, true, &nal), &mut out);
    assert_eq!(out.len(), 1, "one byte over 4 MiB is dropped");
    assert_eq!(d.counts.broken, 1);
}

#[test]
fn a_new_ssrc_just_behind_the_old_numbers_is_a_new_stream_not_stale() {
    let mut d = H264Depay::default();
    let mut out = Vec::new();
    d.push(&pkt_of(1, 100, 0, true, IDR), &mut out);
    d.push(&pkt_of(2, 90, 7, true, IDR), &mut out);
    assert_eq!(out.len(), 2);
    assert_eq!((d.counts.stale, d.counts.restarts), (0, 1));
}

#[test]
fn a_new_stream_drops_the_unit_under_way() {
    let mut d = H264Depay::default();
    let mut out = Vec::new();
    d.push(&pkt_of(1, 1, 100, false, P_SLICE), &mut out);
    d.push(&pkt_of(2, 500, 7, true, IDR), &mut out);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].timestamp, 7);
    assert!(out[0].key);
    assert_eq!((d.counts.broken, d.counts.restarts), (1, 1));
    // a second restart counts on
    d.push(&pkt_of(3, 9, 8, true, IDR), &mut out);
    assert_eq!(d.counts.restarts, 2);
}

fn kinds(e: &Events) -> Vec<String> {
    e.0.iter()
        .map(|e| match e {
            Event::Unit(u) => format!("unit {}", u.timestamp),
            Event::Gap => "gap".to_string(),
        })
        .collect()
}

#[test]
fn a_gap_is_handed_on_in_its_place() {
    let mut d = H264Depay::default();
    let mut e = Events::default();
    d.push(&pkt(1, 100, true, IDR), &mut e);
    // seq 2 lost: the unit of 200 is dropped, then the gap, then 300
    d.push(&pkt(3, 200, true, P_SLICE), &mut e);
    d.push(&pkt(4, 300, true, P_SLICE), &mut e);
    assert_eq!(kinds(&e), ["unit 100", "gap", "unit 300"]);
    // a unit closed by the next timestamp's packet comes before that
    // packet's own broken unit's gap
    let mut d = H264Depay::default();
    let mut e = Events::default();
    d.push(&pkt(1, 100, false, P_SLICE), &mut e);
    d.push(&pkt(2, 200, true, &[]), &mut e);
    assert_eq!(kinds(&e), ["unit 100", "gap"]);
    // a new stream is a gap before its first unit
    let mut d = H264Depay::default();
    let mut e = Events::default();
    d.push(&pkt_of(1, 1, 100, true, IDR), &mut e);
    d.push(&pkt_of(2, 50, 9, true, P_SLICE), &mut e);
    assert_eq!(kinds(&e), ["unit 100", "gap", "unit 9"]);
}
