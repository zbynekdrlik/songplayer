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
fn a_refusal_says_what_is_wrong() {
    assert_eq!(RtpError::Short.to_string(), "shorter than its RTP header");
    assert_eq!(RtpError::Version(1).to_string(), "RTP version 1, not 2");
    assert_eq!(
        RtpError::Padding.to_string(),
        "padding longer than the payload"
    );
}

#[test]
fn every_part_may_end_exactly_at_the_datagrams_end() {
    assert_eq!(parse(&[]), Err(RtpError::Short));
    // the bare header: an empty payload
    let d = packet(false, 96, 1, 2, &[]);
    assert_eq!(d.len(), 12);
    assert_eq!(parse(&d).unwrap().payload, &[] as &[u8]);
    // one CSRC and nothing after it
    let mut d = packet(false, 96, 1, 2, &[]);
    d[0] |= 1;
    d.extend_from_slice(&[5; 4]);
    assert_eq!(parse(&d).unwrap().payload, &[] as &[u8]);
    // an extension header of no words and nothing after it
    let mut d = packet(false, 96, 1, 2, &[0xbe, 0xde, 0, 0]);
    d[0] |= 0x10;
    assert_eq!(parse(&d).unwrap().payload, &[] as &[u8]);
    // an extension of one word and nothing after it
    let mut d = packet(false, 96, 1, 2, &[0xbe, 0xde, 0, 1, 9, 9, 9, 9]);
    d[0] |= 0x10;
    assert_eq!(parse(&d).unwrap().payload, &[] as &[u8]);
    // padding that takes the whole payload
    let mut d = packet(false, 96, 1, 2, &[7, 7, 3]);
    d[0] |= 0x20;
    assert_eq!(parse(&d).unwrap().payload, &[] as &[u8]);
}

#[test]
fn the_extension_length_is_read_from_its_own_two_bytes() {
    let mut d = packet(false, 96, 1, 2, &[]);
    d[0] = 0x80 | 0x10 | 1; // an extension, one CSRC
    d.extend_from_slice(&[0xff; 4]); // the CSRC, unlike the length's bytes
    d.extend_from_slice(&[0xbe, 0xde, 0, 1]); // extension header, 1 word
    d.extend_from_slice(&[9, 9, 9, 9]); // its word
    d.extend_from_slice(&[7, 8]); // the payload
    assert_eq!(parse(&d).unwrap().payload, &[7, 8]);
}
