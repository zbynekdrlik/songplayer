//! #364: H.264 out of RTP (RFC 6184, packetization-mode 1 — what GStreamer's
//! `rtph264pay` sends): single NAL units, STAP-A aggregates and FU-A
//! fragments, assembled into one Annex B access unit per RTP timestamp
//! (each NAL behind a `00 00 00 01` start code: the form the #360 decoder
//! takes).
//!
//! An access unit ends at the marker bit, or when a packet of a new
//! timestamp arrives first. A lost packet (a gap in the sequence numbers)
//! or a malformed one breaks the unit under way: it is dropped whole, never
//! decoded with a hole, and the depacketizer says so in its order
//! ([`Sink::gap`]): the share's video queue then waits for the next key
//! unit (`VideoQueue::gap`), as it does after a new stream. A loss right
//! after a unit that
//! ended drops the NEXT unit (its first packets are gone); after a unit
//! that had not ended it drops both, as the lost packets could be either's.
//! A packet at most [`MAX_REORDER`] behind the last one (duplicate /
//! reordered on loopback) is ignored and counted. A new SSRC, or a jump of
//! the sequence over [`MAX_GAP`] either way, is a NEW stream (UxPlay's
//! pipeline started again): the unit under way is dropped and the stream
//! is taken from that packet, never read as a loss or as stale.

use super::rtp::Packet;

const START_CODE: [u8; 4] = [0, 0, 0, 1];
/// A packet this far behind the last one is a reorder, ignored.
pub const MAX_REORDER: u16 = 64;
/// A gap this long is still a loss inside one stream.
pub const MAX_GAP: u16 = 1024;
/// One access unit is bound at 4 MiB (the share's own unit limit).
pub const MAX_UNIT_BYTES: usize = 4_194_304;

/// One whole access unit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unit {
    pub timestamp: u32,
    /// Holds an IDR slice (NAL type 5).
    pub key: bool,
    pub data: Vec<u8>,
}

/// Where the depacketizer hands what it made, in order.
pub trait Sink {
    /// A whole access unit.
    fn unit(&mut self, unit: Unit);
    /// A unit was dropped, or a new stream began: what follows needs a key
    /// unit.
    fn gap(&mut self);
}

/// Units only (the gaps are counted, not handed on).
impl Sink for Vec<Unit> {
    fn unit(&mut self, unit: Unit) {
        self.push(unit);
    }
    fn gap(&mut self) {}
}

/// One thing the depacketizer handed on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Unit(Unit),
    Gap,
}

/// Units and gaps, in the order they came.
#[derive(Debug, Default)]
pub struct Events(pub Vec<Event>);

impl Sink for Events {
    fn unit(&mut self, unit: Unit) {
        self.0.push(Event::Unit(unit));
    }
    fn gap(&mut self) {
        self.0.push(Event::Gap);
    }
}

/// What the depacketizer counted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DepayCounts {
    pub units: u64,
    /// Units dropped because a packet of theirs was lost or malformed.
    pub broken: u64,
    /// Packets missing from the sequence.
    pub lost: u64,
    /// New streams taken (a new SSRC or a far jump of the sequence).
    pub restarts: u64,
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
    /// A packet of the unit under way was taken (its drop is counted).
    started: bool,
    last_seq: Option<u16>,
    ssrc: Option<u32>,
    pub counts: DepayCounts,
}

impl H264Depay {
    /// Take one packet; a unit it completes is pushed to `out`.
    pub fn push(&mut self, p: &Packet<'_>, out: &mut impl Sink) {
        let mut lost = 0u16;
        match (self.ssrc, self.last_seq) {
            (Some(ssrc), Some(last)) if ssrc == p.ssrc => {
                let ahead = p.seq.wrapping_sub(last);
                let behind = last.wrapping_sub(p.seq);
                if behind <= MAX_REORDER {
                    // `ahead` 0 is `behind` 0: a duplicate
                    self.counts.stale += 1;
                    return;
                }
                if ahead <= MAX_GAP {
                    lost = ahead - 1;
                } else {
                    self.restart(out);
                }
            }
            (Some(_), _) => self.restart(out),
            (None, _) => {}
        }
        self.ssrc = Some(p.ssrc);
        self.last_seq = Some(p.seq);
        if lost > 0 {
            self.counts.lost += u64::from(lost);
            // the unit under way, when it had not ended, lost its tail
            self.break_unit();
        }
        if self.timestamp.is_some_and(|ts| ts != p.timestamp) {
            self.finish(out);
            if lost > 0 {
                // ... and this unit its head
                self.break_unit();
            }
        }
        self.timestamp = Some(p.timestamp);
        self.started = true;
        if self.add(p.payload).is_err() {
            self.break_unit();
        }
        if p.marker {
            self.finish(out);
        }
    }

    /// A new session: forget the stream, keep the counts (they run on for
    /// the receiver's life).
    pub fn new_session(&mut self) {
        *self = Self {
            counts: self.counts,
            ..Self::default()
        };
    }

    /// A new stream: drop the unit under way, forget the old numbers.
    fn restart(&mut self, out: &mut impl Sink) {
        self.counts.restarts += 1;
        self.break_unit();
        self.finish(out);
        // the new stream's first units may refer to pictures never sent
        out.gap();
        self.timestamp = None;
        self.last_seq = None;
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
                    // a size, then that many bytes (an empty NAL: `nal` refuses)
                    let Some((size, tail)) = rest.split_first_chunk::<2>() else {
                        return Err(());
                    };
                    let n = usize::from(u16::from_be_bytes(*size));
                    if tail.len() < n {
                        return Err(());
                    }
                    self.nal(&tail[..n])?;
                    rest = &tail[n..];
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
                    // disjoint bits: a sum (a `|` leaves an equivalent mutant)
                    let nal_header = (first & 0xe0) + (header & 0x1f);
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
        self.broken = true;
        self.in_fragment = false;
        self.data.clear();
    }

    fn finish(&mut self, out: &mut impl Sink) {
        let data = std::mem::take(&mut self.data);
        let unfinished = self.in_fragment;
        if self.started && (self.broken || unfinished) {
            self.counts.broken += 1;
            out.gap();
        }
        if !self.broken
            && !unfinished
            && !data.is_empty()
            && let Some(timestamp) = self.timestamp
        {
            self.counts.units += 1;
            out.unit(Unit {
                timestamp,
                key: self.key,
                data,
            });
        }
        self.key = false;
        self.broken = false;
        self.in_fragment = false;
        self.started = false;
    }
}

#[cfg(test)]
#[path = "h264_depay_tests.rs"]
mod tests;
