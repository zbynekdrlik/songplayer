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

fn stream(stream: &str, from: &str, port: u16) -> VbanSound {
    VbanSound {
        stream: stream.to_string(),
        from: from.to_string(),
        port,
    }
}

fn listener(vban: VbanSound) -> (Arc<LiveNdi>, VbanIn) {
    let live = Arc::new(LiveNdi::new(1, item(Some(vban)), None));
    let mut vban = VbanIn::new(live.clone());
    vban.follow();
    (live, vban)
}

/// Our own sender.
struct Sender {
    out: UdpSocket,
    encoder: VbanEncoder,
}

impl Sender {
    fn new() -> Self {
        let out = UdpSocket::bind("127.0.0.1:0").unwrap();
        let encoder = VbanEncoder::default();
        Self { out, encoder }
    }

    /// One block at `level`.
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

    /// Send until `live` heard sound of `level`.
    fn until_heard(
        &mut self,
        live: &LiveNdi,
        stream: &str,
        port: u16,
        level: f32,
    ) -> Vec<(i64, Vec<f32>)> {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            assert!(Instant::now() < end, "{stream} was not heard");
            self.send(stream, port, level);
            std::thread::sleep(Duration::from_millis(5));
            let mut came = live.feed().take_sound();
            came.retain(|(_, samples)| (samples[0] - level).abs() < 1e-4);
            if !came.is_empty() {
                return came.into();
            }
        }
    }
}

fn until_free(port: u16) {
    let end = Instant::now() + Duration::from_secs(20);
    while UdpSocket::bind(("0.0.0.0", port)).is_err() {
        assert!(Instant::now() < end, "the port stays taken");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn the_items_stream_is_heard_and_a_change_goes_to_another() {
    let (first, second) = (free_port(), free_port());
    let mut sender = Sender::new();
    let (live, mut vban) = listener(stream("cg", "127.0.0.1", first));
    let came = sender.until_heard(&live, "cg", first, 0.5);
    assert_eq!(came[0].1.len(), 400, "200 frames");

    live.set(item(Some(stream("b", "", second))));
    vban.follow();
    sender.until_heard(&live, "b", second, 0.25);
    until_free(first);
    live.set(item(None));
    vban.follow();
    until_free(second);
}

/// A paused item, or the one before, takes the sound from no other.
#[test]
fn items_share_a_port() {
    let port = free_port();
    let mut sender = Sender::new();
    let (paused, first) = listener(stream("cg", "", port));
    sender.until_heard(&paused, "cg", port, 0.5);
    let (live, second) = listener(stream("cg", "", port));
    let (other, third) = listener(stream("b", "", port));
    sender.until_heard(&live, "cg", port, 0.25);
    sender.until_heard(&paused, "cg", port, 0.25);
    assert!(other.feed().take_sound().is_empty(), "not its stream");
    sender.until_heard(&other, "b", port, 0.75);
    drop((first, third));
    sender.until_heard(&live, "cg", port, 0.5);
    drop(second);
    until_free(port);
}

#[test]
fn a_taken_port_is_tried_again() {
    let port = free_port();
    let taken = UdpSocket::bind(("0.0.0.0", port)).unwrap();
    let (live, _vban) = listener(stream("cg", "", port));
    std::thread::sleep(LOOK);
    drop(taken);
    Sender::new().until_heard(&live, "cg", port, 0.5);
}

#[test]
fn one_sender_is_heard_until_it_is_quiet() {
    let [a, b] = [1, 2].map(|n| Ipv4Addr::new(10, 0, 0, n));
    let good = packet(3, 2, 2, 1, &[0, 0x40, 0, 0x40, 0, 0x40, 0, 0x40]);
    let any = stream("cg", "", 1);
    let start = Instant::now();
    let mut coming = Coming::default();
    assert!(coming.is_quiet(start));
    // Another stream's sender is nobody.
    assert_eq!(coming.take(&stream("x", "", 1), &good, b, start), None);
    let mut at = |sender, ms: u64| {
        let now = start + Duration::from_millis(ms);
        let came = coming.take(&any, &good, sender, now);
        (came.map(|(at, _)| at), coming.is_quiet(now + QUIET))
    };
    assert_eq!(at(a, 0), (Some(0), false));
    assert_eq!(at(a, 10), (Some(416), false));
    assert_eq!(at(b, 2_010), (None, true), "a is not quiet yet");
    assert_eq!(at(b, 2_011), (Some(833), false));
    assert_eq!(at(a, 2_012).0, None);

    let mut coming = Coming::default();
    let from_b = stream("cg", "10.0.0.2", 1);
    assert_eq!(coming.take(&from_b, &good, a, start), None);
    assert!(coming.take(&from_b, &good, b, start).is_some());
}
