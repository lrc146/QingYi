//! Generate the original 译 monogram at native Windows shell sizes, with no
//! desktop, installed fonts, image files or external tools required.
const STROKES: &[(f32, f32, f32, f32)] = &[
    (13., 12., 18., 17.),
    (10.5, 26., 17.5, 26.),
    (17.5, 26., 17.5, 48.5),
    (17.5, 48.5, 23., 43.),
    (27., 13., 48., 13.),
    (48., 13., 43., 20.),
    (43., 20., 34., 26.),
    (34., 26., 24.5, 29.),
    (29., 17., 37., 23.),
    (37., 23., 44., 26.5),
    (44., 26.5, 52.5, 29.),
    (28., 36., 49., 36.),
    (25., 44., 52., 44.),
    (38.5, 30., 38.5, 53.),
];
fn ink(x: f32, y: f32, weight: f32) -> bool {
    STROKES.iter().any(|&(x0, y0, x1, y1)| {
        let (dx, dy) = (x1 - x0, y1 - y0);
        let u = (((x - x0) * dx + (y - y0) * dy) / (dx * dx + dy * dy)).clamp(0., 1.);
        let (a, b) = (x - x0 - u * dx, y - y0 - u * dy);
        a * a + b * b <= weight * weight
    })
}
/// The built-in gradient of the shell icon: `TOP` at the top left, `BOTTOM`
/// at the bottom right, with the monogram in white.
const TOP: u32 = 0x7964e1;
const BOTTOM: u32 = 0x4b3dab;
fn chan(c: u32, shift: u32) -> f32 {
    ((c >> shift) & 0xff) as f32
}
fn image(edge: usize) -> Vec<u8> {
    image_on(edge, TOP, BOTTOM, 0xffffff)
}
fn image_on(edge: usize, top: u32, bottom: u32, ink_color: u32) -> Vec<u8> {
    // ICO stores bottom-up BGRA with a second 1-bit mask. Pixels use straight
    // alpha; a shell selecting this size performs the final premultiplication.
    let n = edge as u32;
    let mut out = Vec::new();
    for d in [40, n, 2 * n, 1 | (32 << 16), 0, n * n * 4, 0, 0, 0, 0] {
        out.extend(d.to_le_bytes());
    }
    let stride = edge.div_ceil(32) * 4;
    let mut mask = vec![0u8; stride * edge];
    let grid = if edge <= 48 { 6 } else { 3 };
    let weight = if edge <= 20 { 2.1 } else { 1.86 };
    for y in (0..edge).rev() {
        for x in 0..edge {
            let mut count = 0;
            let mut white = 0;
            for v in 0..grid {
                for u in 0..grid {
                    let coord = |p: usize, s: usize| {
                        (p as f32 + (s as f32 + 0.5) / grid as f32) * 64. / edge as f32
                    };
                    let (fx, fy) = (coord(x, u), coord(y, v));
                    let (a, b) = (
                        ((fx - 32.).abs() - 16.).max(0.),
                        ((fy - 32.).abs() - 16.).max(0.),
                    );
                    if a * a + b * b > 15. * 15. {
                        continue;
                    }
                    count += 1;
                    white += ink(fx, fy, weight) as usize;
                }
            }
            if count == 0 {
                mask[(edge - 1 - y) * stride + x / 8] |= 128 >> (x % 8);
            }
            let k = (x + y) as f32 / (2 * edge) as f32;
            let color = |shift: u32| {
                let (left, right, target) = (chan(top, shift), chan(bottom, shift), chan(ink_color, shift));
                let base = left + (right - left) * k;
                (base + (target - base) * white as f32 / count.max(1) as f32).round() as u8
            };
            out.extend([
                color(0),
                color(8),
                color(16),
                (255 * count / (grid * grid)) as u8,
            ]);
        }
    }
    out.extend(mask);
    out
}
/// Return top-down BGRA pixels for direct GPUI display, without caching a BMP asset.
pub fn mark_pixels(edge: usize, top: u32, bottom: u32, ink_color: u32) -> Vec<u8> {
    let ico = image_on(edge, top, bottom, ink_color);
    let mut pixels = Vec::with_capacity(edge * edge * 4);
    for row in ico[40..40 + edge * edge * 4].chunks_exact(edge * 4).rev() {
        pixels.extend_from_slice(row);
    }
    pixels
}
/// The GPUI brand mark and the shell ICO use the same antialiased strokes.
/// A V4 header preserves the transparent corners in the BMP decoder.
pub fn mark() -> Vec<u8> {
    mark_on(TOP, BOTTOM, 0xffffff)
}
/// The same monogram on a caller-chosen gradient, so the in-app brand mark can
/// follow the accent colour while the shell icon keeps the built-in one.
pub fn mark_on(top: u32, bottom: u32, ink_color: u32) -> Vec<u8> {
    const EDGE: u32 = 96;
    let len = EDGE * EDGE * 4;
    let offset: u32 = 14 + 108;
    let mut bmp = b"BM".to_vec();
    for v in [
        offset + len,
        0,
        offset,
        108,
        EDGE,
        EDGE,
        1 | (32 << 16),
        3,
        len,
        0,
        0,
        0,
        0,
        0xff0000,
        0x00ff00,
        0x0000ff,
        0xff000000,
        0x73524742,
    ] {
        bmp.extend(v.to_le_bytes());
    }
    bmp.resize(offset as usize, 0);
    bmp.extend_from_slice(&image_on(EDGE as usize, top, bottom, ink_color)[40..40 + len as usize]);
    bmp
}

pub fn make() -> Vec<u8> {
    let sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256];
    let mut b = vec![0u8, 0, 1, 0, sizes.len() as u8, 0];
    let mut offset = 6 + 16 * sizes.len();
    let mut bits = Vec::new();
    for size in sizes {
        let pixels = image(size);
        b.extend([size as u8, size as u8, 0, 0, 1, 0, 32, 0]);
        b.extend((pixels.len() as u32).to_le_bytes());
        b.extend((offset as u32).to_le_bytes());
        offset += pixels.len();
        bits.extend(pixels);
    }
    b.extend(bits);
    b
}
