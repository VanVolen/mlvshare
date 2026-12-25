//! Turns the three Windows pointer formats into a PNG the viewer can use as
//! its own cursor, which makes pointer movement feel instant.
use anyhow::Result;
use windows::Win32::Graphics::Dxgi::DXGI_OUTDUPL_POINTER_SHAPE_INFO;

pub struct Shape {
    pub w: u32,
    pub h: u32,
    pub hx: u32,
    pub hy: u32,
    pub rgba: Vec<u8>,
}

pub fn convert(info: &DXGI_OUTDUPL_POINTER_SHAPE_INFO, data: &[u8]) -> Option<Shape> {
    let (w, pitch) = (info.Width as usize, info.Pitch as usize);
    let h = if info.Type == 1 { info.Height as usize / 2 } else { info.Height as usize };
    if w == 0 || h == 0 || w > 256 || h > 256 || data.len() < pitch * info.Height as usize {
        return None;
    }
    let mut rgba = vec![0u8; w * h * 4];
    // Pixels that invert the screen cannot be a normal cursor: draw them
    // black with a white outline.
    let mut invert = vec![false; w * h];
    for y in 0..h {
        for x in 0..w {
            let o = (y * w + x) * 4;
            if info.Type == 1 {
                let bit = |row: usize| data[row * pitch + x / 8] >> (7 - x % 8) & 1 == 1;
                match (bit(y), bit(y + h)) {
                    (false, white) => {
                        let v = if white { 255 } else { 0 };
                        rgba[o..o + 4].copy_from_slice(&[v, v, v, 255]);
                    }
                    (true, true) => invert[y * w + x] = true,
                    (true, false) => {}
                }
            } else {
                let p = &data[y * pitch + x * 4..][..4];
                let (b, g, r, a) = (p[0], p[1], p[2], p[3]);
                if info.Type == 2 {
                    rgba[o..o + 4].copy_from_slice(&[r, g, b, a]);
                } else if a == 0 {
                    rgba[o..o + 4].copy_from_slice(&[r, g, b, 255]);
                } else if (r, g, b) != (0, 0, 0) {
                    invert[y * w + x] = true;
                }
            }
        }
    }
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            if invert[i] {
                rgba[i * 4..i * 4 + 4].copy_from_slice(&[0, 0, 0, 255]);
            } else if rgba[i * 4 + 3] == 0 {
                let near = (y.saturating_sub(1)..=(y + 1).min(h - 1)).any(|ny| (x.saturating_sub(1)..=(x + 1).min(w - 1)).any(|nx| invert[ny * w + nx]));
                if near {
                    rgba[i * 4..i * 4 + 4].copy_from_slice(&[255, 255, 255, 255]);
                }
            }
        }
    }
    Some(Shape { w: w as u32, h: h as u32, hx: info.HotSpot.x.max(0) as u32, hy: info.HotSpot.y.max(0) as u32, rgba })
}

impl Shape {
    pub fn png(&self) -> Result<Vec<u8>> {
        let mut out = vec![];
        let mut e = png::Encoder::new(&mut out, self.w, self.h);
        e.set_color(png::ColorType::Rgba);
        e.set_depth(png::BitDepth::Eight);
        e.write_header()?.write_image_data(&self.rgba)?;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::POINT;
    #[test]
    fn mono_beam_gets_outline() {
        // 8x3, AND mask all ones, XOR sets one pixel: a tiny inverting beam.
        let info = DXGI_OUTDUPL_POINTER_SHAPE_INFO { Type: 1, Width: 8, Height: 6, Pitch: 1, HotSpot: POINT { x: 3, y: 1 } };
        let s = convert(&info, &[0xFF, 0xFF, 0xFF, 0, 0b0001_0000, 0]).unwrap();
        let px = |x: usize, y: usize| &s.rgba[(y * 8 + x) * 4..][..4];
        assert_eq!(px(3, 1), [0, 0, 0, 255]);
        assert_eq!(px(2, 1), [255, 255, 255, 255]);
        assert_eq!(px(7, 1)[3], 0);
        assert!(s.png().unwrap().starts_with(b"\x89PNG"));
    }
}
