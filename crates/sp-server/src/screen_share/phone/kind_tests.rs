use super::*;

#[test]
fn the_kinds_clock_is_whole_ticks_of_both_rates() {
    let k = AIRPLAY;
    assert_eq!(k.video_units() * VIDEO_CLOCK, k.units_per_s);
    assert_eq!(k.audio_units() * i64::from(k.audio_rate), k.units_per_s);
    assert_eq!((k.video_units(), k.audio_units()), (49, 100));
}
