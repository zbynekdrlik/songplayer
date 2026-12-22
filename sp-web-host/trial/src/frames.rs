//! What the painted pictures say: how evenly they came, and whether a page
//! that numbers its pictures lost or repeated some.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The number a test page draws: `CODE_CELLS` squares of `CODE_CELL` pixels
/// from the left edge, white = 1. First the mark 1010, then 16 bits of the
/// page's own picture counter, 16 bits of its clock in 1/60 s, and a parity
/// bit. `pages/numbered.html` draws the same.
pub const CODE_CELL: usize = 24;
pub const CODE_CELLS: usize = 4 + 32 + 1;
pub const CODE_WIDTH: usize = CODE_CELL * CODE_CELLS;
/// The row that runs through the middle of the squares.
pub const CODE_ROW: usize = 52;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Code {
    /// The page's picture counter (one per `requestAnimationFrame`).
    pub counter: u16,
    /// The page's clock, in 1/60 s.
    pub slot: u16,
}

/// Read the number out of one BGRA row; `None` when none is there.
pub fn decode_code(row: &[u8]) -> Option<Code> {
    let mut bits = [0u32; CODE_CELLS];
    for (i, bit) in bits.iter_mut().enumerate() {
        let at = (i * CODE_CELL + CODE_CELL / 2) * 4;
        let px = row.get(at..at + 3)?;
        let sum: u32 = px.iter().map(|&v| u32::from(v)).sum();
        *bit = u32::from(sum > 3 * 128);
    }
    if bits[..4] != [1, 0, 1, 0] {
        return None;
    }
    let value = bits[4..36].iter().fold(0u32, |v, b| (v << 1) + b);
    if value.count_ones() % 2 != bits[36] {
        return None;
    }
    let [a, b, c, d] = value.to_be_bytes();
    Some(Code {
        counter: u16::from_be_bytes([a, b]),
        slot: u16::from_be_bytes([c, d]),
    })
}

/// One painted picture.
#[derive(Debug, Clone, Copy)]
pub struct Paint {
    pub at_us: u64,
    pub code: Option<Code>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Spread {
    pub p50: f64,
    pub p95: f64,
    pub p99: f64,
    pub max: f64,
}

/// Nearest-rank percentiles; all zero when there is nothing.
pub fn spread(mut values: Vec<f64>) -> Spread {
    values.sort_by(f64::total_cmp);
    let at = |p: f64| {
        let rank = (p * values.len() as f64).ceil() as usize;
        values.get(rank.max(1) - 1).copied().unwrap_or_default()
    };
    Spread {
        p50: at(0.50),
        p95: at(0.95),
        p99: at(0.99),
        max: at(1.0),
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Numbers {
    /// Pictures whose number could be read.
    pub read: u64,
    /// Pictures the page drew that never arrived.
    pub lost: u64,
    /// Pictures that arrived with the number of the one before.
    pub repeated: u64,
    /// Between two pictures with a new number: how even the page really is.
    pub new_ms: Spread,
    /// Of these, the ones longer than one and a half periods.
    pub new_late: u64,
    /// SongPlayer takes the newest picture 30 times a second. How far the
    /// page's clock moved between two takes, in 1/60 s, and how often: an
    /// even playback is all "2".
    pub step_at_30: BTreeMap<u16, u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PaintStats {
    pub pictures: u64,
    pub per_second: f64,
    pub interval_ms: Spread,
    /// Intervals longer than one and a half periods.
    pub late: u64,
    pub numbers: Option<Numbers>,
}

pub fn analyse(paints: &[Paint], fps: u32) -> PaintStats {
    let intervals: Vec<f64> = paints
        .windows(2)
        .map(|w| (w[1].at_us - w[0].at_us) as f64 / 1000.0)
        .collect();
    let total_ms: f64 = intervals.iter().sum();
    let late_over = 1500.0 / f64::from(fps);
    PaintStats {
        pictures: paints.len() as u64,
        per_second: if total_ms > 0.0 {
            intervals.len() as f64 * 1000.0 / total_ms
        } else {
            0.0
        },
        late: intervals.iter().filter(|&&i| i > late_over).count() as u64,
        interval_ms: spread(intervals),
        numbers: numbers(paints, late_over),
    }
}

fn numbers(paints: &[Paint], late_over: f64) -> Option<Numbers> {
    let coded: Vec<(u64, Code)> = paints
        .iter()
        .filter_map(|p| Some((p.at_us, p.code?)))
        .collect();
    let first = coded.first()?.0;
    let last = coded.last()?.0;
    let mut out = Numbers {
        read: coded.len() as u64,
        ..Numbers::default()
    };
    let mut new_ms = Vec::new();
    let mut new = coded[0];
    for &picture in &coded[1..] {
        match picture.1.counter.wrapping_sub(new.1.counter) {
            0 => out.repeated += 1,
            n => {
                out.lost += u64::from(n) - 1;
                new_ms.push((picture.0 - new.0) as f64 / 1000.0);
                new = picture;
            }
        }
    }
    out.new_late = new_ms.iter().filter(|&&ms| ms > late_over).count() as u64;
    out.new_ms = spread(new_ms);
    let mut next = 0;
    let mut before: Option<Code> = None;
    for k in 0.. {
        let boundary = first + k * 1_000_000 / 30;
        if boundary > last {
            break;
        }
        while coded.get(next).is_some_and(|c| c.0 <= boundary) {
            next += 1;
        }
        let newest = coded[next - 1].1;
        if let Some(before) = before {
            let step = newest.slot.wrapping_sub(before.slot);
            *out.step_at_30.entry(step).or_default() += 1;
        }
        before = Some(newest);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The row a page would draw.
    fn row(counter: u16, slot: u16) -> Vec<u8> {
        let value = (u32::from(counter) << 16) + u32::from(slot);
        let mut bits = vec![1, 0, 1, 0];
        bits.extend((0..32).rev().map(|i| (value >> i) & 1));
        bits.push(value.count_ones() % 2);
        bits.iter()
            .flat_map(|&b| [if b == 1 { 255u8 } else { 0 }; 4].repeat(CODE_CELL))
            .collect()
    }

    fn paint(at_us: u64, counter: u16, slot: u16) -> Paint {
        Paint {
            at_us,
            code: Some(Code { counter, slot }),
        }
    }

    #[test]
    fn a_drawn_number_is_read_back() {
        for (c, s) in [(0, 0), (1, 2), (65535, 40000), (0x1234, 0xfedc)] {
            let r = row(c, s);
            assert_eq!(r.len(), CODE_WIDTH * 4);
            assert_eq!(
                decode_code(&r),
                Some(Code {
                    counter: c,
                    slot: s
                })
            );
        }
    }

    #[test]
    fn a_wrong_picture_gives_no_number() {
        assert_eq!(decode_code(&vec![255; CODE_WIDTH * 4]), None);
        assert_eq!(decode_code(&vec![0; CODE_WIDTH * 4]), None);
        assert_eq!(decode_code(&[0; 8]), None);
        let mut torn = row(5, 5);
        for px in torn[10 * CODE_CELL * 4..11 * CODE_CELL * 4].iter_mut() {
            *px = 255 - *px;
        }
        assert_eq!(decode_code(&torn), None, "the parity must catch it");
    }

    #[test]
    fn even_pictures_have_one_step_and_no_late_one() {
        let paints: Vec<Paint> = (0..600u16)
            .map(|i| paint(u64::from(i) * 1_000_000 / 60, i, i))
            .collect();
        let s = analyse(&paints, 60);
        assert_eq!(s.pictures, 600);
        assert!((s.per_second - 60.0).abs() < 0.1, "{}", s.per_second);
        assert_eq!(s.late, 0);
        let n = s.numbers.unwrap();
        assert_eq!((n.read, n.lost, n.repeated), (600, 0, 0));
        assert_eq!(n.step_at_30.keys().copied().collect::<Vec<_>>(), [2]);
    }

    #[test]
    fn a_hole_is_late_lost_and_uneven() {
        let paints = [
            paint(0, 65534, 10),
            paint(16_667, 65535, 11),
            paint(66_667, 2, 14),
            paint(83_334, 2, 15),
            paint(100_000, 3, 16),
        ];
        let s = analyse(&paints, 60);
        assert_eq!(s.late, 1);
        let n = s.numbers.unwrap();
        assert_eq!((n.lost, n.repeated), (2, 1), "the counter wraps at 65536");
        // 16.7, 50 and (over the repeated one) 33.3 ms.
        assert_eq!((n.new_late, n.new_ms.max), (2, 50.0));
        assert_eq!(n.step_at_30.values().sum::<u64>(), 3);
        assert!(n.step_at_30.contains_key(&1));
    }

    #[test]
    fn a_page_without_numbers_has_none() {
        let p = Paint {
            at_us: 0,
            code: None,
        };
        let s = analyse(&[p], 60);
        assert_eq!((s.pictures, s.per_second), (1, 0.0));
        assert_eq!(s.numbers, None);
        assert_eq!(analyse(&[], 60).pictures, 0);
    }

    #[test]
    fn percentiles_are_nearest_rank() {
        let s = spread((1..=100).map(f64::from).collect());
        assert_eq!((s.p50, s.p95, s.p99, s.max), (50.0, 95.0, 99.0, 100.0));
        assert_eq!(spread(vec![]), Spread::default());
    }
}
