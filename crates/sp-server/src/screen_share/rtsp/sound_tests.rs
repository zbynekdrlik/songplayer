use super::*;

/// A tone through libopus' own encoder.
pub fn encoded_tone(channels: Channels, packets: usize) -> Vec<Vec<u8>> {
    let mut enc = opus::Encoder::new(RTSP_AUDIO_RATE, channels, opus::Application::Audio).unwrap();
    let ch = channels as usize;
    (0..packets)
        .map(|p| {
            let pcm: Vec<f32> = (0..960)
                .flat_map(|i| {
                    let t = (p * 960 + i) as f32 / RTSP_AUDIO_RATE as f32;
                    vec![0.5 * (t * 440.0 * std::f32::consts::TAU).sin(); ch]
                })
                .collect();
            enc.encode_vec_float(&pcm, 4_000).unwrap()
        })
        .collect()
}

fn level(pcm: &[f32]) -> f32 {
    (pcm.iter().map(|s| s * s).sum::<f32>() / pcm.len() as f32).sqrt()
}

#[test]
fn a_tone_comes_back_at_its_level_in_both_channels() {
    for channels in [Channels::Stereo, Channels::Mono] {
        let mut sound = Sound::new().unwrap();
        let mut last = Vec::new();
        for p in encoded_tone(channels, 20) {
            last = sound.decode(&p).unwrap().to_vec();
            assert_eq!(last.len(), 960 * 2, "20 ms, two channels");
        }
        let left: Vec<f32> = last.iter().copied().step_by(2).collect();
        let right: Vec<f32> = last.iter().copied().skip(1).step_by(2).collect();
        for side in [left, right] {
            // a sine of 0.5 has 0.354
            assert!((level(&side) - 0.354).abs() < 0.03, "{}", level(&side));
        }
    }
}

#[test]
fn what_is_no_opus_is_none_and_the_next_packet_plays() {
    let mut sound = Sound::new().unwrap();
    assert!(sound.decode(&[]).is_none());
    // code 3 with a frame count of 0 (RFC 6716 §3.2.5: must not be)
    assert!(sound.decode(&[0x03, 0x00]).is_none());
    let good = encoded_tone(Channels::Stereo, 1);
    assert_eq!(sound.decode(&good[0]).unwrap().len(), 1_920);
}
