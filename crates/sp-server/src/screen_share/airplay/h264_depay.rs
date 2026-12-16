//! #364: H.264 out of RTP (RFC 6184, packetization-mode 1 — what GStreamer's
//! `rtph264pay` sends): single NAL units, STAP-A aggregates and FU-A
//! fragments, assembled into one Annex B access unit per RTP timestamp
//! (each NAL behind a `00 00 00 01` start code: the form the #360 decoder
//! takes).
//!
//! An access unit ends at the marker bit, or when a packet of a new
//! timestamp arrives first. A lost packet (a gap in the sequence numbers)
//! or a malformed one breaks the unit under way: it is dropped whole, never
//! decoded with a hole — the share's video queue then waits for the next
//! key unit (`VideoQueue::needs_key`). A packet at or behind the last one
//! (duplicate / reordered on loopback) is ignored and counted.

use super::rtp::{Packet, seq_ahead};

const START_CODE: [u8; 4] = [0, 0, 0, 1];
/// One access unit is bound at 4 MiB (the share's own unit limit).
pub const MAX_UNIT_BYTES: usize = 4 * 1024 * 1024;

/// One whole access unit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unit {
    pub timestamp: u32,
    /// Holds an IDR slice (NAL type 5).
    pub key: bool,
    pub data: Vec<u8>,
}

/// What the depacketizer counted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DepayCounts {
    pub units: u64,
    /// Units dropped because a packet of theirs was lost or malformed.
    pub broken: u64,
    /// Packets missing from the sequence.
    pub lost: u64,
    /// Packets at or behind the last one, ignored.
    pub stale: u64,
}

#[derive(Debug, Default)]
pub struct H264Depay {
    data: Vec<u8>,
    timestamp: Option<u32>,
    key: bool,
    broken: bool,
    /// A FU-A NAL under way.
    in_fragment: bool,
    last_seq: Option<u16>,
    pub counts: DepayCounts,
}

impl H264Depay {
    /// Take one packet; a unit it completes is pushed to `out`.
    pub fn push(&mut self, p: &Packet<'_>, out: &mut Vec<Unit>) {
        if let Some(last) = self.last_seq {
            match seq_ahead(last, p.seq) {
                None => {
                    self.counts.stale += 1;
                    return;
                }
                Some(1) => {}
                Some(gap) => {
                    self.counts.lost += u64::from(gap - 1);
                    self.break_unit();
                }
            }
        }
        self.last_seq = Some(p.seq);
        if self.timestamp.is_some_and(|ts| ts != p.timestamp) {
            self.finish(out);
        }
        self.timestamp = Some(p.timestamp);
        if self.add(p.payload).is_err() {
            self.break_unit();
        }
        if p.marker {
            self.finish(out);
        }
    }

    fn add(&mut self, payload: &[u8]) -> Result<(), ()> {
        let Some(&first) = payload.first() else {
            return Err(());
        };
        match first & 0x1f {
            1..=23 => {
                if self.in_fragment {
                    return Err(());
                }
                self.nal(payload)
            }
            24 => {
                if self.in_fragment {
                    return Err(());
                }
                let mut rest = &payload[1..];
                if rest.is_empty() {
                    return Err(());
                }
                while !rest.is_empty() {
                    if rest.len() < 2 {
                        return Err(());
                    }
                    let n = usize::from(u16::from_be_bytes([rest[0], rest[1]]));
                    if n == 0 || rest.len() < 2 + n {
                        return Err(());
                    }
                    self.nal(&rest[2..2 + n])?;
                    rest = &rest[2 + n..];
                }
                Ok(())
            }
            28 => {
                if payload.len() < 3 {
                    return Err(());
                }
                let header = payload[1];
                let (start, end) = (header & 0x80 != 0, header & 0x40 != 0);
                let body = &payload[2..];
                if start {
                    if self.in_fragment {
                        return Err(());
                    }
                    let nal_header = (first & 0xe0) | (header & 0x1f);
                    self.nal(&[nal_header])?;
                    self.in_fragment = true;
                } else if !self.in_fragment {
                    return Err(());
                }
                self.extend(body)?;
                if end {
                    self.in_fragment = false;
                }
                Ok(())
            }
            // STAP-B, MTAP16/24, FU-B (interleaved mode) and reserved types.
            _ => Err(()),
        }
    }

    /// One whole NAL unit (or a fragment's first byte) behind a start code.
    fn nal(&mut self, nal: &[u8]) -> Result<(), ()> {
        if nal.is_empty() {
            return Err(());
        }
        if nal[0] & 0x1f == 5 {
            self.key = true;
        }
        self.extend(&START_CODE)?;
        self.extend(nal)
    }

    fn extend(&mut self, bytes: &[u8]) -> Result<(), ()> {
        if self.broken {
            return Ok(());
        }
        if self.data.len() + bytes.len() > MAX_UNIT_BYTES {
            return Err(());
        }
        self.data.extend_from_slice(bytes);
        Ok(())
    }

    fn break_unit(&mut self) {
        if !self.broken {
            self.counts.broken += 1;
        }
        self.broken = true;
        self.in_fragment = false;
        self.data.clear();
    }

    fn finish(&mut self, out: &mut Vec<Unit>) {
        let data = std::mem::take(&mut self.data);
        let unfinished = self.in_fragment;
        if unfinished && !self.broken {
            self.counts.broken += 1;
        }
        if !self.broken && !unfinished && !data.is_empty() {
            if let Some(timestamp) = self.timestamp {
                self.counts.units += 1;
                out.push(Unit {
                    timestamp,
                    key: self.key,
                    data,
                });
            }
        }
        self.key = false;
        self.broken = false;
        self.in_fragment = false;
    }
}

#[cfg(test)]
#[path = "h264_depay_tests.rs"]
mod tests;
