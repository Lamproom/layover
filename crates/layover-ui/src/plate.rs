//! CPU image buffer for OLED-dimmed Daypress plates and live XRGB frames
//! received from the fault-isolated `layover backdrop` worker.

use anyhow::{Context, Result, bail};
use layover_core::greeter::{MAX_PNG_BYTES, read_bounded};
use std::path::Path;

/// Owned RGB24/XRGB8888 (BGRA byte order on little-endian for Cairo `Format::Rgb24`).
#[derive(Clone, Debug)]
pub struct BackdropImage {
    pub width: u32,
    pub height: u32,
    pub stride: usize,
    pub data: Vec<u8>,
}

impl BackdropImage {
    /// Load a PNG file safely (symlink-free, capped to [`MAX_PNG_BYTES`]) and
    /// optionally scale subpixels down for OLED safety.
    pub fn load_png(path: &Path, dim_scale: f32, max_drive: f32) -> Result<Self> {
        let bytes = read_bounded(path, MAX_PNG_BYTES)?;
        let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
        // Palettes, few bits and 16 bits all come out as 8 bits a channel.
        decoder.set_transformations(png::Transformations::normalize_to_color8());
        let mut reader =
            decoder.read_info().with_context(|| format!("decoding {}", path.display()))?;
        let buf_len = reader
            .output_buffer_size()
            .ok_or_else(|| anyhow::anyhow!("PNG output buffer too large"))?;
        if buf_len > 64 * 1024 * 1024 {
            bail!("decoded PNG exceeds 64 MiB limit");
        }
        let mut raw = vec![0u8; buf_len];
        let info = reader.next_frame(&mut raw)?;
        let w = info.width;
        let h = info.height;
        if w == 0 || h == 0 || w > 8192 || h > 4320 {
            bail!("unsupported PNG dimensions {w}x{h}");
        }
        let stride =
            (w as usize).checked_mul(4).ok_or_else(|| anyhow::anyhow!("stride overflow"))?;
        let mut out =
            vec![
                0u8;
                stride.checked_mul(h as usize).ok_or_else(|| anyhow::anyhow!("size overflow"))?
            ];
        let pixels = (w as usize) * (h as usize);
        let src = &raw[..info.buffer_size()];
        let cx = w as f32 * 0.5;
        let cy = h as f32 * 0.5;
        let max_d = (cx * cx + cy * cy).sqrt().max(1.0);
        let cap = max_drive.clamp(0.05, 1.0);
        let scale = dim_scale.clamp(0.05, 1.0);

        for i in 0..pixels {
            let (r, g, b) = match info.color_type {
                png::ColorType::Rgb => (src[i * 3], src[i * 3 + 1], src[i * 3 + 2]),
                png::ColorType::Rgba => {
                    let a = src[i * 4 + 3] as f32 / 255.0;
                    (
                        (src[i * 4] as f32 * a) as u8,
                        (src[i * 4 + 1] as f32 * a) as u8,
                        (src[i * 4 + 2] as f32 * a) as u8,
                    )
                }
                png::ColorType::Grayscale => (src[i], src[i], src[i]),
                png::ColorType::GrayscaleAlpha => {
                    let a = src[i * 2 + 1] as f32 / 255.0;
                    let v = (src[i * 2] as f32 * a) as u8;
                    (v, v, v)
                }
                png::ColorType::Indexed => {
                    bail!("indexed PNG is not supported; re-export as RGB or RGBA")
                }
            };
            let px = (i % w as usize) as f32;
            let py = (i / w as usize) as f32;
            let vignette = if scale < 0.99 {
                let dx = px - cx;
                let dy = py - cy;
                let dist = (dx * dx + dy * dy).sqrt() / max_d;
                (1.0 - dist * 0.35).clamp(0.55, 1.0)
            } else {
                1.0
            };
            let f = scale * vignette;
            let clamp_ch = |v: u8| ((v as f32 / 255.0 * f).min(cap) * 255.0).round() as u8;
            // Cairo Format::Rgb24 on little-endian is BGRX.
            out[i * 4] = clamp_ch(b);
            out[i * 4 + 1] = clamp_ch(g);
            out[i * 4 + 2] = clamp_ch(r);
            out[i * 4 + 3] = 0xFF;
        }
        Ok(Self { width: w, height: h, stride, data: out })
    }

    /// Wrap raw little-endian BGRX pixels from `layover backdrop`.
    pub fn from_bgrx(width: u32, height: u32, data: Vec<u8>) -> Option<Self> {
        if width == 0 || height == 0 || width > 4096 || height > 2160 {
            return None;
        }
        let stride = (width as usize).checked_mul(4)?;
        let need = stride.checked_mul(height as usize)?;
        (data.len() == need).then_some(Self { width, height, stride, data })
    }
}
