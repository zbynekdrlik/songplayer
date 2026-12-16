//! #364: the RTP header parser, the timestamp unwrap and the sequence order.

use super::*;

fn packet(marker: bool, pt: u8, seq: u16, ts: u32, payload: &[u8]) -> Vec<u8> {
    let mut d = vec![0x80, (u8::from(marker) << 7) | pt];
    d.extend_from_slice(&seq.to_be_bytes());
    d.extend_from_slice(&ts.to_be_bytes());
    d.extend_from_slice(&0x1234_5678u32.to_be_bytes());
    d.extend_from_slice(payload);
    d
}

#[test]
fn a_plain_packet_reads_every_field() {
    let d = packet(true, 96, 0xfffe, 0xdead_beef, &[1, 2, 3]);
    let p = parse(&d).unwrap();
    assert!(p.marker);
    assert_eq!(p.payload_type, 96);
    assert_eq!(p.seq, 0xfffe);
    assert_eq!(p.timestamp, 0xdead_beef);
    assert_eq!(p.ssrc, 0x1234_5678);
    assert_eq!(p.payload, &[1, 2, 3]);
}

#[test]
fn csrcs_an_extension_and_padding_are_taken_off() {
    let mut d = packet(false, 97, 1, 2, &[]);
    d[0] = 0x80 | 0x20 | 0x10 | 2; // padding, extension, 2 CSRCs
    d.extend_from_slice(&[0; 8]); // the CSRCs
    d.extend_from_slice(&[0xbe, 0xde, 0, 1]); // extension header, 1 word
    d.extend_from_slice(&[9, 9, 9, 9]); // its word
    d.extend_from_slice(&[7, 8]); // the payload
    d.extend_from_slice(&[0, 0, 3]); // 3 bytes of padding
    let p = parse(&d).unwrap();
    assert!(!p.marker);
    assert_eq!(p.payload, &[7, 8]);
}

#[test]
fn malformed_datagrams_are_refused() {
    assert_eq!(parse(&[0x80; 11]), Err(RtpError::Short));
    let mut d = packet(false, 96, 0, 0, &[1]);
    d[0] = 0x40;
    assert_eq!(parse(&d), Err(RtpError::Version(1)));
    let mut d = packet(false, 96, 0, 0, &[]);
    d[0] = 0x83; // 3 CSRCs, none present
    assert_eq!(parse(&d), Err(RtpError::Short));
    let mut d = packet(false, 96, 0, 0, &[1, 2]);
    d[0] |= 0x20;
    *d.last_mut().unwrap() = 9; // more padding than payload
    assert_eq!(parse(&d), Err(RtpError::Padding));
    let mut d = packet(false, 96, 0, 0, &[1, 0]);
    d[0] |= 0x20; // a padding count of 0
    assert_eq!(parse(&d), Err(RtpError::Padding));
    let mut d = packet(false, 96, 0, 0, &[]);
    d[0] |= 0x10; // an extension flag with no extension header
    assert_eq!(parse(&d), Err(RtpError::Short));
    let mut d = packet(false, 96, 0, 0, &[0xbe, 0xde, 0, 2, 0, 0, 0, 0]);
    d[0] |= 0x10; // the extension claims 2 words, holds 1
    assert_eq!(parse(&d), Err(RtpError::Short));
}

#[test]
fn the_timestamp_unwraps_both_ways() {
    let mut u = Unwrap::default();
    assert_eq!(u.next(u32::MAX - 10), i64::from(u32::MAX - 10));
    assert_eq!(u.next(5), i64::from(u32::MAX) + 6);
    assert_eq!(u.next(1), i64::from(u32::MAX) + 2);
    assert_eq!(u.next(u32::MAX - 1), i64::from(u32::MAX) - 1);
}

#[test]
fn sequence_order_is_modular() {
    assert_eq!(seq_ahead(10, 11), Some(1));
    assert_eq!(seq_ahead(0xffff, 1), Some(2));
    assert_eq!(seq_ahead(10, 10), None);
    assert_eq!(seq_ahead(10, 9), None);
    assert_eq!(seq_ahead(0, 0x8000), None);
    assert_eq!(seq_ahead(0, 0x7fff), Some(0x7fff));
}
