//! #272: the setting `program_max_arena_offset_ms`: where Resolume Arena's
//! own frames put the origin of the grid `SP-program-MAX` is paced on, or
//! `off` (the primary display's refresh paces it, as before #272).

use crate::config::phase_ms_as_us;

/// While the sends follow Arena's own frames, the grid's "vblank" is Arena's
/// picture at wall-bridge minus this, in ms (decimals allowed). Read with
/// MAX's settings every 5 s.
pub const SETTING_PROGRAM_MAX_ARENA_OFFSET_MS: &str = "program_max_arena_offset_ms";
/// The default, µs, so that Arena's read of the texture lies where the
/// phases were calibrated: 8 ms after the vblank (9.10.2026). Measured
/// 22.12.2026: the wall judders with the send 2.33 ms after the vblank and
/// Arena's present 6.0–6.5 ms after it, so the read is 3.7–4.2 ms before
/// the present; the picture arrives 0 … 0.5 ms after it (the middle of the
/// engine's window). 8 + (3.7 … 4.2) + (0 … 0.5) = 11.7 … 12.7.
pub const DEFAULT_PROGRAM_MAX_ARENA_OFFSET_US: u64 = 12_200;

/// The stored setting in µs, by `program_max_vblank_phase_us`'s rule; `off`
/// (trimmed, any case) is `None`.
pub fn program_max_arena_offset_us(raw: Option<&str>) -> Option<u64> {
    let off = raw.is_some_and(|v| v.trim().eq_ignore_ascii_case("off"));
    (!off).then(|| phase_ms_as_us(raw, DEFAULT_PROGRAM_MAX_ARENA_OFFSET_US))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arenas_offset_is_ms_from_zero_to_under_a_second() {
        let key = SETTING_PROGRAM_MAX_ARENA_OFFSET_MS;
        assert_eq!(key, "program_max_arena_offset_ms");
        assert_eq!(program_max_arena_offset_us(None), Some(12_200));
        assert_eq!(program_max_arena_offset_us(Some(" 14.75\n")), Some(14_750));
        assert_eq!(program_max_arena_offset_us(Some("0")), Some(0));
        for invalid in ["1000", "-1", "", "no", "offf"] {
            assert_eq!(program_max_arena_offset_us(Some(invalid)), Some(12_200));
        }
    }

    #[test]
    fn off_is_the_way_back_to_the_display() {
        assert_eq!(program_max_arena_offset_us(Some("off")), None);
        assert_eq!(program_max_arena_offset_us(Some(" OFF\n")), None);
    }
}
