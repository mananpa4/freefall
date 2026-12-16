//! One screenshot from the client.

use std::sync::Arc;

use data_encoding::BASE64;

#[derive(Debug, Clone, Default)]
pub struct Frame {
    pub jpeg: Arc<Vec<u8>>,
    pub width: i64,
    pub height: i64,
    /// Session time it arrived at.
    pub t: f64,
    pub seq: u64,
    /// The client's own clock when the pixels were captured.
    pub captured: Option<f64>,
    pub display: Option<u32>,
    /// `[x, y, w, h]` in global points, for a target-app capture.
    pub region: Option<[f64; 4]>,
    /// The pixels differ from the frame before it.
    pub changed: bool,
    /// Where they differ, `[x, y, w, h]`; empty: nowhere. None: not said.
    pub changed_rect: Option<Vec<i64>>,
    /// Windows in the captured area.
    pub windows: Option<u32>,
    /// The client's clock when it sent the frame.
    pub client_ts: Option<f64>,
    /// What a crop shows, for the next turn's prompt.
    pub label: String,
}

impl Frame {
    pub fn b64(&self) -> String {
        BASE64.encode(&self.jpeg)
    }

    pub fn data_url(&self) -> String {
        format!("data:image/jpeg;base64,{}", self.b64())
    }
}

/// Width and height from the JPEG's frame header; None when it is not a JPEG.
pub fn jpeg_size(data: &[u8]) -> Option<(i64, i64)> {
    if !data.starts_with(&[0xff, 0xd8]) {
        return None;
    }
    let mut i = 2;
    loop {
        while *data.get(i)? != 0xff {
            i += 1;
        }
        while *data.get(i)? == 0xff {
            i += 1;
        }
        let marker = data[i];
        i += 1;
        if matches!(marker, 0x01 | 0xd0..=0xd7) {
            continue;
        }
        if matches!(marker, 0xd9 | 0xda) {
            return None;
        }
        let be = |at: usize| Some(i64::from(u16::from_be_bytes([*data.get(at)?, *data.get(at + 1)?])));
        let length = be(i)?;
        if matches!(marker, 0xc0..=0xcf) && !matches!(marker, 0xc4 | 0xc8 | 0xcc) {
            let (h, w) = (be(i + 3)?, be(i + 5)?);
            return (w > 0 && h > 0).then_some((w, h));
        }
        if length < 2 {
            return None;
        }
        i += length as usize;
    }
}
