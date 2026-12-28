/// App mark: a small square growing into a large one. Straight-alpha RGBA.
pub fn rgba(size: u32) -> Vec<u8> {
    let inside = |x: f32, y: f32, left: f32, top: f32, side: f32, radius: f32| {
        let half = side / 2.0;
        let dx = ((x - left - half).abs() - half + radius).max(0.0);
        let dy = ((y - top - half).abs() - half + radius).max(0.0);
        (x - left - half).abs() <= half && (y - top - half).abs() <= half && dx * dx + dy * dy <= radius * radius
    };
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for py in 0..size {
        for px in 0..size {
            let mut sum = [0u32; 4];
            for s in 0..16 {
                let x = (px as f32 + ((s % 4) as f32 + 0.5) / 4.0) / size as f32;
                let y = (py as f32 + ((s / 4) as f32 + 0.5) / 4.0) / size as f32;
                let color = if inside(x, y, 0.14, 0.5, 0.36, 0.05) {
                    [24, 26, 27]
                } else if inside(x, y, 0.03, 0.03, 0.94, 0.2) {
                    [198, 224, 90]
                } else {
                    continue;
                };
                for c in 0..3 {
                    sum[c] += color[c];
                }
                sum[3] += 1;
            }
            let n = sum[3].max(1);
            out.extend_from_slice(&[(sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8, (sum[3] * 255 / 16) as u8]);
        }
    }
    out
}

/// Classic 32-bit icon image: header, bottom-up BGRA rows, empty AND mask.
pub fn dib(size: u32) -> Vec<u8> {
    let mut out = Vec::new();
    for v in [40u32, size, size * 2, 1 | 32 << 16, 0, size * size * 4, 0, 0, 0, 0] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    for row in rgba(size).chunks_exact(size as usize * 4).rev() {
        out.extend(row.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], p[3]]));
    }
    out.resize(out.len() + (size.div_ceil(32) * 4 * size) as usize, 0);
    out
}
