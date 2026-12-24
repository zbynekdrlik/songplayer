//! Pictures as PNG files.

use std::path::Path;

/// Write a tightly packed BGRA picture as an RGB PNG (a page is opaque).
pub fn write_bgra(path: &Path, width: u32, height: u32, bgra: &[u8]) -> Result<(), String> {
    let want = width as usize * height as usize * 4;
    if bgra.len() != want {
        return Err(format!(
            "a {width}x{height} picture has {want} bytes, not {}",
            bgra.len()
        ));
    }
    let rgb: Vec<u8> = bgra
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| [p[2], p[1], p[0]])
        .collect();
    let fail = |e: &dyn std::fmt::Display| format!("writing {}: {e}", path.display());
    let file = std::fs::File::create(path).map_err(|e| fail(&e))?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|e| fail(&e))?;
    writer.write_image_data(&rgb).map_err(|e| fail(&e))?;
    writer.finish().map_err(|e| fail(&e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_read_back_in_its_colours() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("p.png");
        write_bgra(&path, 2, 1, &[1, 2, 3, 255, 10, 20, 30, 255]).unwrap();
        let file = std::io::BufReader::new(std::fs::File::open(&path).unwrap());
        let mut reader = png::Decoder::new(file).read_info().unwrap();
        let mut out = vec![0; reader.output_buffer_size()];
        reader.next_frame(&mut out).unwrap();
        assert_eq!(out, [3, 2, 1, 30, 20, 10]);
    }

    #[test]
    fn a_picture_of_the_wrong_size_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        assert!(write_bgra(&dir.path().join("p.png"), 2, 2, &[0; 8]).is_err());
    }
}
