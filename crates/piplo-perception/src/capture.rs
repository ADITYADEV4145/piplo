use crate::{Rect, Transform};

pub const MAX_FRAME_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PixelRect {
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
}

#[derive(Clone, Copy, Debug)]
pub struct Provenance {
    pub window_points: Rect,
    pub width_pixels: usize,
    pub height_pixels: usize,
}

impl Provenance {
    pub fn crop(self, region: Rect) -> Option<PixelRect> {
        let region = region.intersection(self.window_points)?;
        let scale_x = self.width_pixels as f64 / self.window_points.width;
        let scale_y = self.height_pixels as f64 / self.window_points.height;
        let pixels = Transform {
            scale_x,
            scale_y,
            offset_x: -self.window_points.x * scale_x,
            offset_y: -self.window_points.y * scale_y,
        }
        .map(region)?;
        let x = (pixels.x.floor() as usize).min(self.width_pixels);
        let y = (pixels.y.floor() as usize).min(self.height_pixels);
        let right = ((pixels.x + pixels.width).ceil() as usize).min(self.width_pixels);
        let bottom = ((pixels.y + pixels.height).ceil() as usize).min(self.height_pixels);
        (right > x && bottom > y).then(|| PixelRect {
            x,
            y,
            width: right - x,
            height: bottom - y,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CropResult {
    Changed(PixelRect),
    Unchanged(PixelRect),
    EmptyOrProtected,
}

/// Reuses one crop buffer in memory; compares actual BGRA bytes, not hashes.
#[derive(Default)]
pub struct CropBuffer {
    previous: Vec<u8>,
    geometry: Option<PixelRect>,
}

impl CropBuffer {
    pub fn observe(
        &mut self,
        mapping: Provenance,
        region: Rect,
        stride: usize,
        bytes: &[u8],
    ) -> Option<CropResult> {
        let len = stride.checked_mul(mapping.height_pixels)?;
        if len > MAX_FRAME_BYTES
            || len > bytes.len()
            || stride < mapping.width_pixels.checked_mul(4)?
        {
            return None;
        }
        let crop = mapping.crop(region)?;
        let offsets = (crop.y..crop.y + crop.height).map(|y| {
            let start = y * stride + crop.x * 4;
            start..start + crop.width * 4
        });
        if !offsets.clone().any(|range| {
            bytes[range]
                .chunks_exact(4)
                .any(|bgra| bgra[3] != 0 && bgra[..3] != [0; 3])
        }) {
            self.clear();
            return Some(CropResult::EmptyOrProtected);
        }
        let row_bytes = crop.width * 4;
        if self.geometry == Some(crop)
            && offsets
                .clone()
                .zip(self.previous.chunks_exact(row_bytes))
                .all(|(range, old)| bytes[range] == *old)
        {
            return Some(CropResult::Unchanged(crop));
        }
        self.clear();
        self.geometry = Some(crop);
        self.previous.reserve_exact(row_bytes * crop.height);
        for range in offsets {
            self.previous.extend_from_slice(&bytes[range]);
        }
        Some(CropResult::Changed(crop))
    }

    pub fn clear(&mut self) {
        self.geometry = None;
        self.previous.fill(0);
        self.previous.clear();
    }

    pub fn queued_bytes(&self) -> usize {
        self.previous.len()
    }
}

impl Drop for CropBuffer {
    fn drop(&mut self) {
        self.clear();
    }
}
