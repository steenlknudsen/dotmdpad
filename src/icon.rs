//! The application icon, drawn procedurally (an "M↓" mark on a rounded tile)
//! so the project needs no binary assets.

/// Signed distance from `p` to the segment `a`-`b`.
fn dist_segment(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (pax, pay) = (p.0 - a.0, p.1 - a.1);
    let (bax, bay) = (b.0 - a.0, b.1 - a.1);
    let h = ((pax * bax + pay * bay) / (bax * bax + bay * bay)).clamp(0.0, 1.0);
    ((pax - bax * h).powi(2) + (pay - bay * h).powi(2)).sqrt()
}

/// Signed distance to a rounded square centred in the unit square.
fn dist_rounded_rect(p: (f32, f32), half: f32, radius: f32) -> f32 {
    let qx = (p.0 - 0.5).abs() - half + radius;
    let qy = (p.1 - 0.5).abs() - half + radius;
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    outside + qx.max(qy).min(0.0) - radius
}

/// RGBA pixels of a `size`×`size` icon.
pub fn rgba(size: u32) -> Vec<u8> {
    let s = size as f32;
    let aa = 1.0 / s; // one pixel, in unit coordinates
    let stroke = 0.045;

    // "M" polyline and the down arrow, in unit coordinates.
    let m = [(0.20, 0.70), (0.20, 0.32), (0.34, 0.50), (0.48, 0.32), (0.48, 0.70)];
    let arrow = [((0.68, 0.32), (0.68, 0.68)), ((0.57, 0.56), (0.68, 0.69)), ((0.79, 0.56), (0.68, 0.69))];

    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let p = ((x as f32 + 0.5) / s, (y as f32 + 0.5) / s);

            let tile = (0.5 - dist_rounded_rect(p, 0.46, 0.12) / aa).clamp(0.0, 1.0);

            let mut d = f32::MAX;
            for w in m.windows(2) {
                d = d.min(dist_segment(p, w[0], w[1]));
            }
            for (a, b) in arrow {
                d = d.min(dist_segment(p, a, b));
            }
            let glyph = (0.5 - (d - stroke) / aa).clamp(0.0, 1.0);

            // Vertical gradient from indigo to violet.
            let t = p.1;
            let bg = [
                (79.0 + (124.0 - 79.0) * t),
                (70.0 + (58.0 - 70.0) * t),
                (229.0 + (237.0 - 229.0) * t),
            ];
            let mix = |c: f32| c + (255.0 - c) * glyph;
            out.extend_from_slice(&[mix(bg[0]) as u8, mix(bg[1]) as u8, mix(bg[2]) as u8, (tile * 255.0) as u8]);
        }
    }
    out
}

#[cfg(not(target_arch = "wasm32"))]
pub fn icon_data() -> egui::IconData {
    const SIZE: u32 = 128;
    egui::IconData { rgba: rgba(SIZE), width: SIZE, height: SIZE }
}

/// The icon as a Windows `.ico` file (16 to 256 pixels, PNG-compressed), for the installer.
#[cfg(any(test, windows))]
pub fn ico_file() -> Vec<u8> {
    const SIZES: [u32; 6] = [16, 24, 32, 48, 64, 256];
    let images: Vec<Vec<u8>> = SIZES
        .iter()
        .map(|&size| {
            let mut png = Vec::new();
            image::RgbaImage::from_raw(size, size, rgba(size))
                .expect("size matches")
                .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
                .expect("PNG encoding in memory");
            png
        })
        .collect();
    let mut ico = Vec::new();
    ico.extend_from_slice(&[0, 0, 1, 0]); // reserved, type 1 = icon
    ico.extend_from_slice(&(SIZES.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * SIZES.len() as u32;
    for (size, png) in SIZES.iter().zip(&images) {
        let dim = if *size >= 256 { 0 } else { *size as u8 }; // 0 means 256
        ico.extend_from_slice(&[dim, dim, 0, 0]);
        ico.extend_from_slice(&1u16.to_le_bytes()); // colour planes
        ico.extend_from_slice(&32u16.to_le_bytes()); // bits per pixel
        ico.extend_from_slice(&(png.len() as u32).to_le_bytes());
        ico.extend_from_slice(&offset.to_le_bytes());
        offset += png.len() as u32;
    }
    for png in images {
        ico.extend_from_slice(&png);
    }
    ico
}

#[cfg(test)]
mod tests {
    #[test]
    fn ico_file_has_all_sizes() {
        let ico = super::ico_file();
        assert_eq!(&ico[..4], &[0, 0, 1, 0]);
        let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
        assert_eq!(count, 6);
        for i in 0..count {
            let entry = &ico[6 + 16 * i..6 + 16 * (i + 1)];
            let len = u32::from_le_bytes(entry[8..12].try_into().unwrap()) as usize;
            let offset = u32::from_le_bytes(entry[12..16].try_into().unwrap()) as usize;
            assert_eq!(&ico[offset..offset + 8], b"\x89PNG\r\n\x1a\n", "entry {i} is a PNG");
            assert!(offset + len <= ico.len());
        }
        assert_eq!(ico[6 + 16 * 5], 0, "the 256 px entry is written as 0");
    }

    #[test]
    fn icon_has_transparent_corners_and_opaque_centre() {
        let size = 64;
        let px = super::rgba(size);
        assert_eq!(px.len(), (size * size * 4) as usize);
        assert_eq!(px[3], 0, "top-left corner is transparent");
        let centre = ((size / 2 * size + size / 2) * 4) as usize;
        assert_eq!(px[centre + 3], 255);
    }
}
