//! The CinderShred icon, drawn in code: a page whose lower half is cut into
//! glowing strips. Used for the window, and by `build.rs` for the .ico file.

/// Samples per pixel along each side, to smooth the edges.
const SAMPLES: u32 = 4;

/// The color at a point on a 64 x 64 drawing, or None where it is see-through.
fn color_at(x: f32, y: f32) -> Option<[u8; 3]> {
    let inside = |left: f32, top: f32, right: f32, bottom: f32| {
        x >= left && x < right && y >= top && y < bottom
    };

    // Rounded dark tile, so the icon shows on light and dark menus.
    let dx = (14.0 - x).max(x - 50.0).max(0.0);
    let dy = (14.0 - y).max(y - 50.0).max(0.0);
    if dx * dx + dy * dy > 13.0 * 13.0 {
        return None;
    }

    // The page. Its top right corner is folded over.
    if inside(16.0, 7.0, 48.0, 31.0) {
        let past_fold = x - y > 32.0;
        if !past_fold {
            let flap = x >= 39.0 && y < 16.0;
            return Some(if flap { [176, 170, 160] } else { [244, 241, 234] });
        }
    }

    // The glowing cut.
    if inside(10.0, 31.0, 54.0, 36.0) {
        return Some([255, 196, 61]);
    }

    // Four strips of different lengths, cooling from orange to red.
    for (i, bottom) in [53.0, 58.0, 50.0, 56.0].into_iter().enumerate() {
        let left = 16.0 + i as f32 * 8.75;
        if inside(left, 36.0, left + 5.75, bottom) {
            let t = (y - 36.0) / 22.0;
            let mix = |a: f32, b: f32| (a + (b - a) * t) as u8;
            return Some([mix(255.0, 214.0), mix(138.0, 48.0), mix(30.0, 32.0)]);
        }
    }

    Some([34, 32, 38])
}

/// The icon as `size` x `size` RGBA pixels, top row first.
pub fn rgba(size: u32) -> Vec<u8> {
    let step = 64.0 / (size * SAMPLES) as f32;
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for py in 0..size {
        for px in 0..size {
            let mut sum = [0u32; 3];
            let mut hits = 0;
            for sy in 0..SAMPLES {
                for sx in 0..SAMPLES {
                    let x = ((px * SAMPLES + sx) as f32 + 0.5) * step;
                    let y = ((py * SAMPLES + sy) as f32 + 0.5) * step;
                    if let Some(c) = color_at(x, y) {
                        hits += 1;
                        for k in 0..3 {
                            sum[k] += u32::from(c[k]);
                        }
                    }
                }
            }
            out.extend(sum.map(|s| (s / hits.max(1)) as u8));
            out.push((hits * 255 / (SAMPLES * SAMPLES)) as u8);
        }
    }
    out
}

/// A Windows .ico file holding one 32-bit image for each size (up to 256).
#[allow(dead_code)] // only the build script calls this
pub fn ico(sizes: &[u32]) -> Vec<u8> {
    let images: Vec<Vec<u8>> = sizes.iter().map(|&s| bitmap(s)).collect();

    let mut out = Vec::new();
    for word in [0u16, 1, sizes.len() as u16] {
        out.extend(word.to_le_bytes());
    }
    let mut offset = 6 + 16 * sizes.len() as u32;
    for (&size, image) in sizes.iter().zip(&images) {
        // A width or height of 256 is written as 0.
        let side = (size % 256) as u8;
        out.extend([side, side, 0, 0]);
        out.extend(1u16.to_le_bytes()); // planes
        out.extend(32u16.to_le_bytes()); // bits per pixel
        out.extend((image.len() as u32).to_le_bytes());
        out.extend(offset.to_le_bytes());
        offset += image.len() as u32;
    }
    out.extend(images.concat());
    out
}

/// One image inside an .ico: a bitmap header, BGRA rows from the bottom up,
/// then an empty 1-bit mask (the alpha channel does that job).
#[allow(dead_code)]
fn bitmap(size: u32) -> Vec<u8> {
    let mut out = Vec::new();
    // Header size, width, and height counted twice (picture plus mask).
    for word in [40, size, size * 2] {
        out.extend(word.to_le_bytes());
    }
    out.extend(1u16.to_le_bytes());
    out.extend(32u16.to_le_bytes());
    out.extend([0u8; 24]);

    for row in rgba(size).chunks_exact(size as usize * 4).rev() {
        for p in row.chunks_exact(4) {
            out.extend([p[2], p[1], p[0], p[3]]);
        }
    }
    let mask_row = size.div_ceil(32) * 4;
    out.resize(out.len() + (mask_row * size) as usize, 0);
    out
}
