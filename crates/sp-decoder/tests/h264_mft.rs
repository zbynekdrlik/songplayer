//! #360: Media Foundation's H.264 decoder MFT through `open_h264_decoder`, on
//! a real stream: `fixtures/share_64x50.h264` (libx264 baseline, a moving
//! test picture, 6 frames, a key frame every 3, one access unit per
//! access-unit delimiter; `fixtures/regen.sh`). 50 rows are no whole number
//! of macroblocks, so the decoder's surface has 64: the visible 64×50 must
//! come out, byte for byte what ffmpeg decodes (`share_64x50.nv12`; H.264
//! decoding is exact), so a wrong stride, chroma offset or crop fails.
#![cfg(windows)]

use sp_decoder::h264::open_h264_decoder;

const PICTURE: usize = 64 * 50 * 3 / 2;

/// The fixture cut at each access-unit delimiter (`00 00 00 01 09`).
fn access_units() -> Vec<Vec<u8>> {
    let data = include_bytes!("fixtures/share_64x50.h264");
    let aud = [0u8, 0, 0, 1, 9];
    let starts: Vec<usize> = (0..data.len() - aud.len())
        .filter(|&i| data[i..i + aud.len()] == aud)
        .collect();
    starts
        .iter()
        .enumerate()
        .map(|(n, &s)| data[s..starts.get(n + 1).copied().unwrap_or(data.len())].to_vec())
        .collect()
}

/// Each unit gives ITS picture at once, the first one too: a window that
/// stands still sends one unit and must not wait for a next one.
#[test]
fn the_mft_decodes_each_access_unit_at_once_to_its_exact_visible_picture() {
    let aus = access_units();
    assert_eq!(aus.len(), 6);
    let expected = include_bytes!("fixtures/share_64x50.nv12");
    let mut decoder = open_h264_decoder().expect("the H.264 decoder MFT opens");
    for (k, au) in aus.iter().enumerate() {
        let ts = 1_000_000 + k as i64 * 333_333;
        let got = decoder.decode(au, ts).expect("decode");
        assert_eq!(got.len(), 1, "unit {k} gives one picture");
        let p = &got[0];
        assert_eq!((p.width, p.height, p.ts_100ns), (64, 50, ts), "unit {k}");
        let want = &expected[k * PICTURE..(k + 1) * PICTURE];
        let off = p.nv12.iter().zip(want).position(|(a, b)| a != b);
        assert_eq!((p.nv12.len(), off), (PICTURE, None), "unit {k}");
    }
}

#[test]
fn a_broken_unit_is_no_panic_and_the_next_key_unit_decodes() {
    let aus = access_units();
    let mut decoder = open_h264_decoder().expect("the H.264 decoder MFT opens");
    let _ = decoder.decode(&[0, 0, 0, 1, 0x65, 0xff, 0xff], 0);
    let got = decoder.decode(&aus[0], 5).expect("decode");
    assert_eq!(got.len(), 1);
    assert_eq!((got[0].width, got[0].height), (64, 50));
}
