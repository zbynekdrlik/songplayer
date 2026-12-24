//! Writes the kept sound as a WAV file, to listen to and to measure again.

use std::path::Path;

/// One channel of 32-bit float samples.
pub fn write_mono(path: &Path, sample_rate: u32, samples: &[f32]) -> Result<(), String> {
    let data = u32::try_from(samples.len() * 4)
        .ok()
        .filter(|&n| n < u32::MAX - 36)
        .ok_or("the sound is too long for a WAV file")?;
    let mut out = Vec::with_capacity(44 + data as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&3u16.to_le_bytes()); // float
    out.extend_from_slice(&1u16.to_le_bytes()); // channels
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&(sample_rate * 4).to_le_bytes());
    out.extend_from_slice(&4u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    out.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
    std::fs::write(path, out).map_err(|e| format!("writing {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_has_its_header_and_samples() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.wav");
        write_mono(&file, 48_000, &[0.5, -1.0]).unwrap();
        let bytes = std::fs::read(&file).unwrap();
        assert_eq!(bytes.len(), 52);
        assert_eq!(&bytes[..4], b"RIFF");
        assert_eq!(bytes[4..8], 44u32.to_le_bytes());
        assert_eq!(bytes[24..28], 48_000u32.to_le_bytes());
        assert_eq!(bytes[40..44], 8u32.to_le_bytes());
        assert_eq!(bytes[44..48], 0.5f32.to_le_bytes());
        assert_eq!(bytes[48..], (-1.0f32).to_le_bytes());
    }
}
