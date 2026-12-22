use super::*;
use crate::report::SideReport;

/// The elements of `data`: (id, body). An unknown size runs to the end.
fn read(mut data: &[u8]) -> Vec<(u32, &[u8])> {
    let mut out = Vec::new();
    while !data.is_empty() {
        let len = data[0].leading_zeros() as usize + 1;
        let id = data[..len].iter().fold(0, |id, &b| id << 8 | u32::from(b));
        let size: [u8; 8] = data[len..len + 8].try_into().unwrap();
        assert_eq!(size[0], 1, "an 8-byte size field");
        let size = u64::from_be_bytes(size) & 0x00FF_FFFF_FFFF_FFFF;
        data = &data[len + 8..];
        let size = if size == 0x00FF_FFFF_FFFF_FFFF {
            data.len()
        } else {
            size as usize
        };
        out.push((id, &data[..size]));
        data = &data[size..];
    }
    out
}

fn find<'a>(elements: &[(u32, &'a [u8])], id: u32) -> &'a [u8] {
    let found: Vec<_> = elements.iter().filter(|e| e.0 == id).collect();
    assert_eq!(found.len(), 1, "element {id:X}");
    found[0].1
}

fn uint(body: &[u8]) -> u64 {
    u64::from_be_bytes(body.try_into().unwrap())
}

/// Three slots from a whole second on, the middle one without a picture.
fn written() -> Vec<u8> {
    let picture = |v: u8| Some(vec![v; WIDTH * HEIGHT]);
    let take = Placed {
        start_100ns: 17_979_624_000_000_000,
        pictures: vec![picture(16), None, picture(235)],
        sound: (0..3 * 1600 * 2).map(|i| i as f32).collect(),
        channels: 2,
        picture_report: SideReport::default(),
        sound_report: SideReport::default(),
        faults: Vec::new(),
        clock_steps: Vec::new(),
        left: Default::default(),
    };
    let mut out = Vec::new();
    write(&mut out, &take).unwrap();
    out
}

#[test]
fn the_header_names_two_raw_tracks_in_100_ns() {
    let file = written();
    let top = read(&file);
    assert_eq!(top.iter().map(|e| e.0).collect::<Vec<_>>(), [EBML, SEGMENT]);
    let ebml = read(top[0].1);
    assert_eq!(find(&ebml, DOC_TYPE), b"matroska");
    assert_eq!(uint(find(&ebml, DOC_TYPE_VERSION)), 4);
    assert_eq!(uint(find(&ebml, DOC_TYPE_READ_VERSION)), 2);
    let segment = read(top[1].1);
    assert_eq!(
        uint(find(&read(find(&segment, INFO)), TIMESTAMP_SCALE)),
        100
    );

    let tracks = read(find(&segment, TRACKS));
    assert_eq!(tracks.len(), 2);
    let (picture, sound) = (read(tracks[0].1), read(tracks[1].1));
    for (n, (track, kind, codec)) in [
        (&picture, 1, "V_UNCOMPRESSED"),
        (&sound, 2, "A_PCM/FLOAT/IEEE"),
    ]
    .iter()
    .enumerate()
    {
        assert_eq!(uint(find(track, TRACK_NUMBER)), n as u64 + 1);
        assert_eq!(uint(find(track, TRACK_UID)), n as u64 + 1);
        assert_eq!(uint(find(track, TRACK_TYPE)), *kind);
        assert_eq!(uint(find(track, FLAG_LACING)), 0);
        assert_eq!(find(track, CODEC_ID), codec.as_bytes());
    }
    let video = read(find(&picture, VIDEO));
    assert_eq!(uint(find(&video, PIXEL_WIDTH)), 320);
    assert_eq!(uint(find(&video, PIXEL_HEIGHT)), 180);
    assert_eq!(find(&video, COLOUR_SPACE), b"I420");
    let audio = read(find(&sound, AUDIO));
    let rate: [u8; 8] = find(&audio, SAMPLING_FREQUENCY).try_into().unwrap();
    assert_eq!(f64::from_be_bytes(rate), 48_000.0);
    assert_eq!(uint(find(&audio, CHANNELS)), 2);
    assert_eq!(uint(find(&audio, BIT_DEPTH)), 32);
}

#[test]
fn each_slot_is_a_cluster_at_its_own_time() {
    let file = written();
    let segment = read(read(&file)[1].1);
    let clusters: Vec<_> = segment
        .iter()
        .filter(|e| e.0 == CLUSTER)
        .map(|e| read(e.1))
        .collect();
    let times: Vec<u64> = clusters.iter().map(|c| uint(find(c, TIMESTAMP))).collect();
    assert_eq!(times, [0, 333_333, 666_666]);

    let blocks = |c: usize| -> Vec<&[u8]> {
        let of = clusters[c].iter().filter(|e| e.0 == SIMPLE_BLOCK);
        of.map(|e| e.1).collect()
    };
    // Track 1 / 2, at the cluster's time, a key frame.
    assert_eq!(blocks(0)[0][..4], [0x81, 0, 0, 0x80]);
    assert_eq!(blocks(0)[1][..4], [0x82, 0, 0, 0x80]);
    let picture = &blocks(2)[0][4..];
    assert_eq!(picture.len(), 320 * 180 * 3 / 2);
    assert!(picture[..320 * 180].iter().all(|&y| y == 235));
    assert!(picture[320 * 180..].iter().all(|&c| c == 128));
    // The hole: no picture, its sound at its own time.
    assert_eq!(blocks(1).len(), 1);
    let sound = blocks(1)[0];
    assert_eq!(sound[0], 0x82);
    assert_eq!(sound.len(), 4 + 1600 * 2 * 4);
    assert_eq!(sound[4..8], 3200f32.to_le_bytes());
    assert_eq!(sound[8..12], 3201f32.to_le_bytes());
}
