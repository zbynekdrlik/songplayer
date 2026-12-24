//! #415: VBAN packets in, over a real socket on this machine.

use sp_core::ndi_item::NdiItem;

use super::*;
use crate::playback::vban_packet::{
    VBAN_BLOCK_SAMPLES, VbanEncoder, VbanFormat, stream_name_bytes,
};

/// A packet of `frames`×`channels` samples `data` in format `bit`.
fn packet(rate: u8, frames: u8, channels: u8, bit: u8, data: &[u8]) -> Vec<u8> {
    let mut packet = VBAN_MAGIC.to_vec();
    packet.extend([rate, frames - 1, channels - 1, bit]);
    packet.extend(stream_name_bytes("cg"));
    packet.extend(7u32.to_le_bytes());
    packet.extend(data);
    packet
}

#[test]
fn each_sample_format_is_read() {
    let i16s = [0x00, 0x40, 0x00, 0xC0];
    let i24s = [0x00, 0x00, 0x40, 0x00, 0x00, 0xC0];
    let i32s = [0, 0, 0, 0x40, 0, 0, 0, 0xC0];
    let floats = [0.5f32.to_le_bytes(), (-0.5f32).to_le_bytes()].concat();
    for (bit, data) in [
        (1, &i16s[..]),
        (2, &i24s[..]),
        (3, &i32s[..]),
        (4, &floats[..]),
    ] {
        let got = read(&packet(3, 1, 2, bit, data), "cg");
        assert_eq!(got, Read::Sound(vec![0.5, -0.5]), "format {bit}");
        assert_eq!(
            read(&packet(3, 1, 2, bit, &data[1..]), "cg"),
            Read::Unreadable
        );
    }
    let low = [[1, 0, 0], [0, 1, 0]].concat();
    let got = read(&packet(3, 1, 2, 2, &low), "cg");
    assert_eq!(
        got,
        Read::Sound(vec![1.0 / 8_388_608.0, 256.0 / 8_388_608.0])
    );
    let bad = [f32::NAN.to_le_bytes(), f32::INFINITY.to_le_bytes()].concat();
    let got = read(&packet(3, 1, 2, 4, &bad), "cg");
    assert_eq!(got, Read::Sound(vec![0.0, 0.0]));
}

#[test]
fn one_channel_is_heard_on_both_sides_and_of_more_the_first_two() {
    let data = [0x00, 0x40, 0x00, 0x20, 0x00, 0x10, 0x00, 0x08, 0x55, 0x55];
    let got = |frames, channels| read(&packet(3, frames, channels, 1, &data), "cg");
    assert_eq!(got(2, 1), Read::Sound(vec![0.5, 0.5, 0.25, 0.25]));
    assert_eq!(got(1, 4), Read::Sound(vec![0.5, 0.25]));
    assert_eq!(got(1, 5), Read::Sound(vec![0.5, 0.25]));
}

#[test]
fn another_packet_is_not_this_stream() {
    let good = packet(3, 1, 2, 1, &[0, 0x40, 0, 0x40]);
    assert_eq!(read(&good, "c"), Read::Other);
    assert_eq!(read(&good, "cg2"), Read::Other);
    assert_eq!(read(&good[..27], "cg"), Read::Other);
    let mut foreign = good.clone();
    foreign[0] = b'X';
    assert_eq!(read(&foreign, "cg"), Read::Other);
    // Text in the same stream's name, then another rate, a coded one.
    let with = |at: usize, value: u8| {
        let mut packet = good.clone();
        packet[at] = value;
        read(&packet, "cg")
    };
    assert_eq!(with(4, 0x43), Read::Other);
    assert_eq!(with(4, 4), Read::Unreadable);
    assert_eq!(with(7, 0x11), Read::Unreadable);
}

fn item(vban: Option<VbanSound>) -> NdiItem {
    NdiItem {
        vban,
        ..NdiItem::default()
    }
}

/// A port that was free a moment ago.
fn free_port() -> u16 {
    let socket = UdpSocket::bind("0.0.0.0:0").unwrap();
    socket.local_addr().unwrap().port()
}

struct Rig {
    live: Arc<LiveNdi>,
    out: UdpSocket,
    encoder: VbanEncoder,
}

impl Rig {
    fn new(vban: VbanSound) -> (Self, VbanIn) {
        let live = Arc::new(LiveNdi::new(1, item(Some(vban)), None));
        let listener = VbanIn::start(live.clone());
        let out = UdpSocket::bind("127.0.0.1:0").unwrap();
        let encoder = VbanEncoder::default();
        (Self { live, out, encoder }, listener)
    }

    /// Our own sender's packets of one block at `level`.
    fn send(&mut self, stream: &str, port: u16, level: f32) {
        let fmt = VbanFormat::PROGRAM;
        let mut packets = crate::playback::vban_packet::empty_packets(fmt);
        let block = vec![level; VBAN_BLOCK_SAMPLES];
        let name = stream_name_bytes(stream);
        self.encoder
            .encode_into(fmt, &name, Some(&block), &mut packets);
        for packet in packets.chunks_exact(fmt.packet_len()) {
            self.out.send_to(packet, ("127.0.0.1", port)).unwrap();
        }
    }

    /// Send until sound of `level` came.
    fn until_heard(&mut self, stream: &str, port: u16, level: f32) -> Vec<(i64, Vec<f32>)> {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            assert!(Instant::now() < end, "{stream} was not heard");
            self.send(stream, port, level);
            std::thread::sleep(Duration::from_millis(5));
            let mut came = self.live.feed().take_sound();
            came.retain(|(_, samples)| (samples[0] - level).abs() < 1e-4);
            if !came.is_empty() {
                return came.into();
            }
        }
    }
}

fn stream(stream: &str, from: &str, port: u16) -> VbanSound {
    VbanSound {
        stream: stream.to_string(),
        from: from.to_string(),
        port,
    }
}

#[test]
fn the_items_stream_is_heard_and_a_change_goes_to_another() {
    let (first, second) = (free_port(), free_port());
    let (mut rig, listener) = Rig::new(stream("cg", "127.0.0.1", first));
    assert!(rig.live.is_quiet(Instant::now()), "nothing came yet");
    let came = rig.until_heard("cg", first, 0.5);
    assert_eq!(came[0].1.len(), 400, "200 frames a packet");
    // The last packet of our block began 7 packets after its first.
    let frame = |at_100ns: i64| (at_100ns * 48_000 + 5_000_000) / 10_000_000;
    assert_eq!(frame(came[0].0) % 200, 0);
    assert_eq!(frame(came[7].0) - frame(came[0].0), 1_400);
    let now = Instant::now();
    assert!(!rig.live.is_quiet(now));
    assert!(rig.live.is_quiet(now + Duration::from_secs(3)));

    rig.live.set(item(Some(stream("b", "", second))));
    rig.until_heard("b", second, 0.25);

    // Another sender's address: nothing.
    rig.live.set(item(Some(stream("b", "10.9.8.7", second))));
    std::thread::sleep(LOOK * 3);
    rig.live.feed().take_sound();
    for _ in 0..20 {
        rig.send("b", second, 0.25);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(rig.live.feed().take_sound().is_empty());

    // The end of the listener frees the port.
    drop(listener);
    let end = Instant::now() + Duration::from_secs(10);
    while UdpSocket::bind(("0.0.0.0", second)).is_err() {
        assert!(Instant::now() < end, "the port stays taken");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_taken_port_is_tried_again() {
    let port = free_port();
    let taken = UdpSocket::bind(("0.0.0.0", port)).unwrap();
    let (mut rig, _listener) = Rig::new(stream("cg", "", port));
    std::thread::sleep(LOOK);
    drop(taken);
    rig.until_heard("cg", port, 0.5);
}
