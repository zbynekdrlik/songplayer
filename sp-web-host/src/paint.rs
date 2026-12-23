//! One picture of the page: count it, read its number, and give the trial
//! the pixels it waits for.

use std::time::Instant;

use sp_web_trial::frames::{CODE_ROW, CODE_WIDTH, Paint, decode_code};
use sp_web_trial::picture::{Pixels, pixel};
use sp_web_trial::report::colour_distance;

use crate::state::{Got, Shared, Want};

/// A pixel changed when a channel moved by more than this.
const CHANGED: u8 = 8;

/// Take one picture. `at` is when CEF handed it over.
pub fn take(shared: &Shared, source: &mut dyn Pixels, at: Instant) {
    let code = if shared.cfg.numbered {
        source
            .part(0, CODE_ROW as u32, CODE_WIDTH as u32, 1)
            .map(|row| decode_code(&row))
            .unwrap_or_else(|e| {
                shared.problem(format!("reading a picture's number: {e}"));
                None
            })
    } else {
        None
    };
    let paint = Paint {
        at_us: shared.at_us(at),
        code,
    };
    let wants: Vec<(u64, Want)> = shared.change(|s| {
        s.add_paint(paint);
        s.wants.iter().map(|(id, want)| (*id, *want)).collect()
    });
    for (id, want) in wants {
        match answer(source, want, at) {
            Ok(None) => {}
            Ok(Some(got)) => shared.change(|s| {
                if s.wants.remove(&id).is_some() {
                    s.got.insert(id, got);
                }
            }),
            Err(e) => {
                shared.change(|s| s.wants.remove(&id));
                shared.problem(format!("reading a picture: {e}"));
            }
        }
    }
}

fn answer(source: &mut dyn Pixels, want: Want, at: Instant) -> Result<Option<Got>, String> {
    Ok(match want {
        Want::Pixel { x, y } => Some(Got::Pixel {
            colour: pixel(source, x, y)?,
            at,
        }),
        Want::Change { x, y, before } => {
            let colour = pixel(source, x, y)?;
            (colour_distance(colour, before) > CHANGED).then_some(Got::Pixel { colour, at })
        }
        Want::Whole => {
            let (width, height) = source.size();
            Some(Got::Whole {
                bgra: source.part(0, 0, width, height)?,
                width,
                height,
            })
        }
    })
}
