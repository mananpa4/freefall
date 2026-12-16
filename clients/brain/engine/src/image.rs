//! Reading, cutting and writing screenshots.

use jpeg_encoder::{ColorType, Encoder};
use miniz_oxide::deflate::compress_to_vec_zlib;
use zune_jpeg::JpegDecoder;
use zune_jpeg::zune_core::bytestream::ZCursor;
use zune_jpeg::zune_core::colorspace::ColorSpace;
use zune_jpeg::zune_core::options::DecoderOptions;

use crate::frame::{Frame, jpeg_size};

const MAX_PIXELS: i64 = 16_000_000;

/// RGB pixels, row by row.
pub struct Image {
    pub w: usize,
    pub h: usize,
    pub rgb: Vec<u8>,
}

/// A whole, readable JPEG of at most 16 megapixels.
pub fn decode(jpeg: &[u8]) -> Result<Image, String> {
    let (w, h) = jpeg_size(jpeg).ok_or("not a JPEG")?;
    if w * h > MAX_PIXELS {
        return Err("frame too large".into());
    }
    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGB);
    let mut d = JpegDecoder::new_with_options(ZCursor::new(jpeg), options);
    let rgb = d.decode().map_err(|e| format!("bad JPEG: {e:?}"))?;
    let (w, h) = (w as usize, h as usize);
    if rgb.len() != w * h * 3 {
        return Err("bad JPEG: wrong size".into());
    }
    Ok(Image { w, h, rgb })
}

impl Image {
    /// The part of `[left, top, right, bottom]` inside the image.
    pub fn crop(&self, b: [i64; 4]) -> Option<Image> {
        let clip = |v: i64, max: usize| v.clamp(0, max as i64) as usize;
        let (l, t, r, b) = (
            clip(b[0], self.w),
            clip(b[1], self.h),
            clip(b[2], self.w),
            clip(b[3], self.h),
        );
        if r <= l || b <= t {
            return None;
        }
        let rows = (t..b).flat_map(|y| &self.rgb[(y * self.w + l) * 3..(y * self.w + r) * 3]);
        Some(Image {
            w: r - l,
            h: b - t,
            rgb: rows.copied().collect(),
        })
    }

    /// Enlarged with bilinear sampling, so small text stays smooth.
    pub fn resize(&self, w: usize, h: usize) -> Image {
        let axis = |i: usize, from: usize, to: usize| {
            let at = ((i as f64 + 0.5) * from as f64 / to as f64 - 0.5).clamp(0.0, from as f64 - 1.0);
            let a = at as usize;
            (a, (a + 1).min(from - 1), at - a as f64)
        };
        let xs: Vec<_> = (0..w).map(|x| axis(x, self.w, w)).collect();
        let mut rgb = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            let (y0, y1, fy) = axis(y, self.h, h);
            for &(x0, x1, fx) in &xs {
                for c in 0..3 {
                    let p = |x: usize, y: usize| f64::from(self.rgb[(y * self.w + x) * 3 + c]);
                    let top = p(x0, y0) * (1.0 - fx) + p(x1, y0) * fx;
                    let low = p(x0, y1) * (1.0 - fx) + p(x1, y1) * fx;
                    rgb.push((top * (1.0 - fy) + low * fy).round() as u8);
                }
            }
        }
        Image { w, h, rgb }
    }

    pub fn jpeg(&self, quality: u8) -> Result<Vec<u8>, String> {
        let side = |v: usize| u16::try_from(v).map_err(|_| "image too large".to_string());
        let mut out = vec![];
        Encoder::new(&mut out, quality)
            .encode(&self.rgb, side(self.w)?, side(self.h)?, ColorType::Rgb)
            .map_err(|e| e.to_string())?;
        Ok(out)
    }

    pub fn png(&self) -> Vec<u8> {
        let mut raw = Vec::with_capacity((self.w * 3 + 1) * self.h);
        for row in self.rgb.chunks(self.w * 3) {
            raw.push(0); // no filter
            raw.extend_from_slice(row);
        }
        let mut head = vec![];
        head.extend((self.w as u32).to_be_bytes());
        head.extend((self.h as u32).to_be_bytes());
        head.extend([8, 2, 0, 0, 0]); // 8-bit RGB
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        for (kind, data) in [
            (b"IHDR", head),
            (b"IDAT", compress_to_vec_zlib(&raw, 6)),
            (b"IEND", vec![]),
        ] {
            out.extend((data.len() as u32).to_be_bytes());
            let at = out.len();
            out.extend(kind);
            out.extend(data);
            let crc = crc32(&out[at..]);
            out.extend(crc.to_be_bytes());
        }
        out
    }
}

fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0u32, |mut c, b| {
        c ^= u32::from(*b);
        for _ in 0..8 {
            c = if c & 1 == 1 { (c >> 1) ^ 0xedb8_8320 } else { c >> 1 };
        }
        c
    })
}

/// The region an `inspect` line asked for, enlarged for the next turn.
pub fn zoom(frame: &Frame, b: [i64; 4]) -> Result<Frame, String> {
    let mut crop = decode(&frame.jpeg)?.crop(b).ok_or("region outside the screenshot")?;
    let scale = (640.0 / crop.w.max(crop.h) as f64).min(4.0);
    if scale > 1.0 {
        crop = crop.resize((crop.w as f64 * scale) as usize, (crop.h as f64 * scale) as usize);
    }
    Ok(Frame {
        jpeg: crop.jpeg(80)?.into(),
        width: crop.w as i64,
        height: crop.h as i64,
        t: frame.t,
        label: format!("inspect ({}, {}, {}, {})", b[0], b[1], b[2], b[3]),
        ..Frame::default()
    })
}

/// The pixels in `b` differ between two frames. Unreadable: they do.
pub fn differs(a: &Frame, c: &Frame, b: [i64; 4]) -> bool {
    let cut = |f: &Frame| decode(&f.jpeg).ok()?.crop(b).map(|i| i.rgb);
    let (a, c) = (cut(a), cut(c));
    a.is_none() || a != c
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grey(w: usize, h: usize, v: u8) -> Image {
        Image {
            w,
            h,
            rgb: vec![v; w * h * 3],
        }
    }

    #[test]
    fn cut_zoom_and_compare() {
        let mut img = grey(64, 48, 200);
        for y in 8..16 {
            for x in 8..16 {
                img.rgb[(y * 64 + x) * 3] = 0;
            }
        }
        let frame = |i: &Image| Frame {
            jpeg: i.jpeg(90).unwrap().into(),
            width: 64,
            height: 48,
            ..Frame::default()
        };
        let (a, b) = (frame(&grey(64, 48, 200)), frame(&img));
        assert!(differs(&a, &b, [0, 0, 24, 24]));
        assert!(!differs(&a, &b, [40, 24, 60, 40]));
        let z = zoom(&b, [8, 8, 24, 16]).unwrap();
        assert_eq!((z.width, z.height), (64, 32));
        assert_eq!(decode(&z.jpeg).unwrap().w, 64);
        assert!(zoom(&b, [64, 0, 70, 10]).is_err());
        assert!(decode(&b.jpeg[..60]).is_err());
    }

    #[test]
    fn png_is_well_formed() {
        let png = grey(3, 2, 7).png();
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(&png[png.len() - 12..], b"\0\0\0\0IEND\xae\x42\x60\x82");
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
    }
}
