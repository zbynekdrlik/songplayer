//! The recording as a Matroska file ffmpeg reads: raw I420 pictures and
//! 32-bit float PCM, one cluster a slot. The time unit is 100 ns, the
//! stamps' own, so the file carries the placement exactly.

use std::io::{self, Write};

use sp_core::genlock::{GENLOCK_GRID_FPS, grid_index_100ns};

use crate::picture::{HEIGHT, WIDTH};
use crate::take::{Placed, SAMPLE_RATE, samples_per_slot, slot_time_100ns};

// Element IDs (RFC 9559), marker bits included.
const EBML: u32 = 0x1A45_DFA3;
const DOC_TYPE: u32 = 0x4282;
const DOC_TYPE_VERSION: u32 = 0x4287;
const DOC_TYPE_READ_VERSION: u32 = 0x4285;
const SEGMENT: u32 = 0x1853_8067;
const INFO: u32 = 0x1549_A966;
const TIMESTAMP_SCALE: u32 = 0x2A_D7B1;
const MUXING_APP: u32 = 0x4D80;
const WRITING_APP: u32 = 0x5741;
const TRACKS: u32 = 0x1654_AE6B;
const TRACK_ENTRY: u32 = 0xAE;
const TRACK_NUMBER: u32 = 0xD7;
const TRACK_UID: u32 = 0x73C5;
const TRACK_TYPE: u32 = 0x83;
const FLAG_LACING: u32 = 0x9C;
const CODEC_ID: u32 = 0x86;
const VIDEO: u32 = 0xE0;
const PIXEL_WIDTH: u32 = 0xB0;
const PIXEL_HEIGHT: u32 = 0xBA;
const COLOUR_SPACE: u32 = 0x2E_B524;
const AUDIO: u32 = 0xE1;
const SAMPLING_FREQUENCY: u32 = 0xB5;
const CHANNELS: u32 = 0x9F;
const BIT_DEPTH: u32 = 0x6264;
const CLUSTER: u32 = 0x1F43_B675;
const TIMESTAMP: u32 = 0xE7;
const SIMPLE_BLOCK: u32 = 0xA3;

const PICTURE_TRACK: u8 = 1;
const SOUND_TRACK: u8 = 2;
/// Nanoseconds a time unit.
const UNIT_NS: u64 = 100;
/// The size field of a segment that runs to the end of the file.
const UNKNOWN_SIZE: [u8; 8] = [0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF];
/// Video-range chroma of a gray picture.
const NEUTRAL_CHROMA: u8 = 128;

fn push_id(out: &mut Vec<u8>, id: u32) {
    let bytes = id.to_be_bytes();
    let lead = bytes.iter().take_while(|&&b| b == 0).count();
    out.extend(&bytes[lead..]);
}

/// An element with an 8-byte size field.
fn element(id: u32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(body.len() + 12);
    push_id(&mut out, id);
    let mut size = (body.len() as u64).to_be_bytes();
    size[0] = 0x01;
    out.extend(size);
    out.extend(body);
    out
}

fn number(id: u32, value: u64) -> Vec<u8> {
    element(id, &value.to_be_bytes())
}

/// A key-frame block of `track` at its cluster's own time.
fn block(track: u8, data: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(data.len() + 4);
    body.extend([0x80 + track, 0, 0, 0x80]);
    body.extend(data);
    element(SIMPLE_BLOCK, &body)
}

fn track(number_: u8, kind: u64, codec: &str, settings: Vec<u8>) -> Vec<u8> {
    let number_ = u64::from(number_);
    let body = [
        number(TRACK_NUMBER, number_),
        number(TRACK_UID, number_),
        number(TRACK_TYPE, kind),
        number(FLAG_LACING, 0),
        element(CODEC_ID, codec.as_bytes()),
        settings,
    ]
    .concat();
    element(TRACK_ENTRY, &body)
}

fn header(channels: usize) -> Vec<u8> {
    let ebml = [
        element(DOC_TYPE, b"matroska"),
        number(DOC_TYPE_VERSION, 4),
        number(DOC_TYPE_READ_VERSION, 2),
    ]
    .concat();
    let info = [
        number(TIMESTAMP_SCALE, UNIT_NS),
        element(MUXING_APP, b"sp_program_recorder"),
        element(WRITING_APP, b"sp_program_recorder"),
    ]
    .concat();
    let video = [
        number(PIXEL_WIDTH, WIDTH as u64),
        number(PIXEL_HEIGHT, HEIGHT as u64),
        element(COLOUR_SPACE, b"I420"),
    ]
    .concat();
    let audio = [
        element(SAMPLING_FREQUENCY, &f64::from(SAMPLE_RATE).to_be_bytes()),
        number(CHANNELS, channels as u64),
        number(BIT_DEPTH, 32),
    ]
    .concat();
    let tracks = [
        track(PICTURE_TRACK, 1, "V_UNCOMPRESSED", element(VIDEO, &video)),
        track(SOUND_TRACK, 2, "A_PCM/FLOAT/IEEE", element(AUDIO, &audio)),
    ]
    .concat();
    let mut out = element(EBML, &ebml);
    push_id(&mut out, SEGMENT);
    out.extend(UNKNOWN_SIZE);
    out.extend(element(INFO, &info));
    out.extend(element(TRACKS, &tracks));
    out
}

/// Write `take`. A slot without a picture gets no video block; its sound
/// block is always there.
pub fn write(out: &mut impl Write, take: &Placed) -> io::Result<()> {
    out.write_all(&header(take.channels))?;
    let first = grid_index_100ns(take.start_100ns, GENLOCK_GRID_FPS);
    let chroma = [NEUTRAL_CHROMA; WIDTH * HEIGHT / 2];
    let block_len = samples_per_slot() * take.channels;
    let blocks = take.sound.chunks_exact(block_len);
    for (n, (picture, sound)) in take.pictures.iter().zip(blocks).enumerate() {
        let mut cluster = number(TIMESTAMP, slot_time_100ns(first, n) as u64);
        if let Some(luma) = picture {
            cluster.extend(block(PICTURE_TRACK, &[luma, &chroma[..]].concat()));
        }
        let pcm: Vec<u8> = sound.iter().flat_map(|s| s.to_le_bytes()).collect();
        cluster.extend(block(SOUND_TRACK, &pcm));
        out.write_all(&element(CLUSTER, &cluster))?;
    }
    out.flush()
}

#[cfg(test)]
#[path = "mkv_tests.rs"]
mod tests;
