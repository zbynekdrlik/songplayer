//! #289 step 3: how early an output's blocks come (`outputs[i].margin_us`),
//! a child module of `audio_out.rs`. A block's margin is the time left when
//! it reached the output until it would have been too late: for a VBAN
//! output until its first packet is due, for an ASIO / Dante one until the
//! card's ring would fail a callback. Pure.

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};

/// A block with less than this left came just in time: the audio fault
/// ledger's `thin_margin` risk (5 ms).
pub const THIN_MARGIN_100NS: i64 = 50_000;
/// The margins kept: the last minute's blocks.
pub const MARGIN_WINDOW: usize = 1_800;
/// The figures are made anew once every this many blocks (a second): the
/// sort never runs on every step of an output's thread.
pub const MARGIN_REFRESH: u32 = 30;

/// `outputs[i].margin_us`, over the last minute (µs, negative: too late).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarginStatus {
    pub p50: i64,
    /// 99 % of the blocks had at least this.
    pub p99: i64,
    pub min: i64,
}

/// The figures of `margins` (µs); `None` of none.
pub fn figures(margins: impl IntoIterator<Item = i64>) -> Option<MarginStatus> {
    let mut v: Vec<i64> = margins.into_iter().collect();
    v.sort_unstable();
    Some(MarginStatus {
        p50: *v.get(v.len() / 2)?,
        p99: *v.get(v.len() / 100)?,
        min: *v.first()?,
    })
}

/// One output's hand-offs: its blocks' margins, the thin ones and the late
/// ones, since the output was built.
#[derive(Clone, Debug, Default)]
pub struct HandOffs {
    margins: VecDeque<i64>,
    since: u32,
    shown: Option<MarginStatus>,
    thin: u64,
    late: u64,
}

impl HandOffs {
    /// A block came with `margin_100ns` left.
    pub fn came(&mut self, margin_100ns: i64) {
        self.thin += u64::from((0..THIN_MARGIN_100NS).contains(&margin_100ns));
        if self.margins.len() == MARGIN_WINDOW {
            self.margins.pop_front();
        }
        self.margins.push_back(margin_100ns / 10);
        if self.since == 0 {
            self.shown = figures(self.margins.iter().copied());
        }
        self.since = (self.since + 1) % MARGIN_REFRESH;
    }

    /// A block did not come in time: one more late block (the count now).
    pub fn note_late(&mut self) -> u64 {
        self.late += 1;
        self.late
    }

    /// Blocks that did not come in time.
    pub fn late(&self) -> u64 {
        self.late
    }

    /// Blocks that came with under [`THIN_MARGIN_100NS`] left.
    pub fn thin(&self) -> u64 {
        self.thin
    }

    /// The margins' figures (up to a second old); `None` before any block.
    pub fn margin_us(&self) -> Option<MarginStatus> {
        self.shown
    }
}

#[cfg(test)]
#[path = "output_margin_tests.rs"]
mod tests;
