//! Small pictures of the controllers for the overlay.
//!
//! Photos with the background removed, baked at build time into
//! premultiplied BGRA (`assets/*.bgra`: width and height as little-endian
//! u16, then the pixels) and scaled down here with an area filter, so no
//! image decoder is needed. Sources and licences: `assets/CREDITS.md`.

use senso_proto::Model;

static DUALSHOCK4: &[u8] = include_bytes!("../assets/dualshock4.bgra");
static DUALSENSE: &[u8] = include_bytes!("../assets/dualsense.bgra");

/// The baked photo of `model`: width, height and pixels.
fn source(model: Model) -> (usize, usize, &'static [u8]) {
    let raw = match model {
        Model::DualShock4 => DUALSHOCK4,
        Model::DualSense => DUALSENSE,
    };
    let w = usize::from(u16::from_le_bytes([raw[0], raw[1]]));
    let h = usize::from(u16::from_le_bytes([raw[2], raw[3]]));
    (w, h, &raw[4..4 + w * h * 4])
}

/// Draws `model` in a `width` x `height` box, centred and fitted. Returns
/// premultiplied BGRA, top-down rows.
pub fn draw(model: Model, width: usize, height: usize) -> Vec<u8> {
    let mut pixels = vec![0u8; width * height * 4];
    let (sw, sh, src) = source(model);
    // Fit inside the box, never enlarging past the baked size.
    let scale = (width as f32 / sw as f32)
        .min(height as f32 / sh as f32)
        .min(1.0);
    let (dw, dh) = (
        ((sw as f32 * scale).round() as usize).clamp(1, width),
        ((sh as f32 * scale).round() as usize).clamp(1, height),
    );
    let (ox, oy) = ((width - dw) / 2, (height - dh) / 2);
    for y in 0..dh {
        // The source rows and columns this pixel covers.
        let y0 = y * sh / dh;
        let y1 = ((y + 1) * sh / dh).max(y0 + 1);
        for x in 0..dw {
            let x0 = x * sw / dw;
            let x1 = ((x + 1) * sw / dw).max(x0 + 1);
            let mut acc = [0u32; 4];
            for sy in y0..y1 {
                for sx in x0..x1 {
                    let s = (sy * sw + sx) * 4;
                    for (a, v) in acc.iter_mut().zip(&src[s..s + 4]) {
                        *a += u32::from(*v);
                    }
                }
            }
            let n = ((y1 - y0) * (x1 - x0)) as u32;
            let o = ((oy + y) * width + ox + x) * 4;
            for (i, a) in acc.iter().enumerate() {
                pixels[o + i] = ((a + n / 2) / n) as u8;
            }
        }
    }
    pixels
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alpha(p: &[u8], x: usize, y: usize) -> u8 {
        p[(y * 96 + x) * 4 + 3]
    }

    #[test]
    fn both_models_fill_the_middle_and_leave_corners_clear() {
        for model in [Model::DualShock4, Model::DualSense] {
            let p = draw(model, 96, 64);
            assert_eq!(alpha(&p, 48, 30), 255);
            assert_eq!(alpha(&p, 0, 0), 0);
            assert_eq!(alpha(&p, 95, 63), 0);
            // Premultiplied: no channel above alpha.
            assert!(p.chunks(4).all(|c| c[..3].iter().all(|&v| v <= c[3])));
        }
    }

    #[test]
    fn the_models_look_different() {
        let a = draw(Model::DualShock4, 60, 40);
        let b = draw(Model::DualSense, 60, 40);
        assert_ne!(a, b);
    }

    #[test]
    fn baked_files_match_their_header() {
        for raw in [DUALSHOCK4, DUALSENSE] {
            let w = usize::from(u16::from_le_bytes([raw[0], raw[1]]));
            let h = usize::from(u16::from_le_bytes([raw[2], raw[3]]));
            assert_eq!(raw.len(), 4 + w * h * 4);
        }
    }
}

#[cfg(test)]
mod preview {
    /// Writes the pictures as PPM on a white and a dark background, to
    /// look at them: `SENSO_PICTURES=dir cargo test preview`.
    #[test]
    fn preview() {
        let Some(dir) = std::env::var_os("SENSO_PICTURES") else {
            return;
        };
        for (name, model) in [
            ("ds4", super::Model::DualShock4),
            ("ds5", super::Model::DualSense),
        ] {
            for (bg_name, bg) in [("light", 0xF9u32), ("dark", 0x2C)] {
                let (w, h) = (240, 160);
                let p = super::draw(model, w, h);
                let mut out = format!("P6 {w} {h} 255\n").into_bytes();
                for c in p.chunks(4) {
                    let a = u32::from(c[3]);
                    for ch in [c[2], c[1], c[0]] {
                        out.push((u32::from(ch) + bg * (255 - a) / 255) as u8);
                    }
                }
                let path = std::path::Path::new(&dir).join(format!("{name}-{bg_name}.ppm"));
                std::fs::write(path, out).unwrap();
            }
        }
    }
}
