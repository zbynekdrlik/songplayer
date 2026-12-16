//! #364: one RTP packet (RFC 3550 §5.1) as UxPlay's forwarding pipelines
//! send it to SongPlayer on 127.0.0.1 (`-vrtp` H.264, `-artp` L16).
//!
//! Only what the receiver needs: the marker, the payload type, the sequence
//! number, the timestamp and the payload with the CSRC list, the header
//! extension and the padding taken off. A malformed packet is an error,
//! never a panic (the socket is bound to loopback, but any local program can
//! write to it).

/// One parsed RTP packet; `payload` borrows the datagram.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Packet<'a> {
    pub marker: bool,
    pub payload_type: u8,
    pub seq: u16,
    pub timestamp: u32,
    pub ssrc: u32,
    pub payload: &'a [u8],
}

/// Why a datagram is not an RTP packet this receiver takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RtpError {
    /// Shorter than the fixed 12-byte header (or than its CSRCs / extension).
    Short,
    /// Version is not 2.
    Version(u8),
    /// The padding count is larger than what follows the header.
    Padding,
}

impl std::fmt::Display for RtpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RtpError::Short => write!(f, "shorter than its RTP header"),
            RtpError::Version(v) => write!(f, "RTP version {v}, not 2"),
            RtpError::Padding => write!(f, "padding longer than the payload"),
        }
    }
}

/// Parse one datagram.
pub fn parse(d: &[u8]) -> Result<Packet<'_>, RtpError> {
    if d.len() < 12 {
        return Err(RtpError::Short);
    }
    let version = d[0] >> 6;
    if version != 2 {
        return Err(RtpError::Version(version));
    }
    let padding = d[0] & 0x20 != 0;
    let extension = d[0] & 0x10 != 0;
    let csrc_count = usize::from(d[0] & 0x0f);
    let mut start = 12 + 4 * csrc_count;
    if d.len() < start {
        return Err(RtpError::Short);
    }
    if extension {
        if d.len() < start + 4 {
            return Err(RtpError::Short);
        }
        let words = usize::from(u16::from_be_bytes([d[start + 2], d[start + 3]]));
        start += 4 + 4 * words;
        if d.len() < start {
            return Err(RtpError::Short);
        }
    }
    let mut end = d.len();
    if padding {
        let pad = usize::from(d[end - 1]);
        if pad == 0 || pad > end - start {
            return Err(RtpError::Padding);
        }
        end -= pad;
    }
    Ok(Packet {
        marker: d[1] & 0x80 != 0,
        payload_type: d[1] & 0x7f,
        seq: u16::from_be_bytes([d[2], d[3]]),
        timestamp: u32::from_be_bytes([d[4], d[5], d[6], d[7]]),
        ssrc: u32::from_be_bytes([d[8], d[9], d[10], d[11]]),
        payload: &d[start..end],
    })
}

/// An RTP timestamp unwrapped past its 32-bit wrap: each new stamp is taken
/// as the nearest 64-bit value to the previous one (a step of under half
/// the range either way), so a stream's clock counts on for days.
#[derive(Clone, Copy, Debug, Default)]
pub struct Unwrap {
    last: Option<i64>,
}

impl Unwrap {
    pub fn next(&mut self, ts: u32) -> i64 {
        let v = match self.last {
            None => i64::from(ts),
            Some(last) => {
                let delta = ts.wrapping_sub(last as u32) as i32;
                last + i64::from(delta)
            }
        };
        self.last = Some(v);
        v
    }
}

/// The forward distance from `prev` to `seq` in sequence-number space, or
/// `None` for a packet at or behind `prev` (a duplicate or a reordered one).
pub fn seq_ahead(prev: u16, seq: u16) -> Option<u16> {
    let d = seq.wrapping_sub(prev);
    (d != 0 && d < 0x8000).then_some(d)
}

#[cfg(test)]
#[path = "rtp_tests.rs"]
mod tests;
