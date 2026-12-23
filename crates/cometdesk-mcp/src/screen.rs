//! Looking at snapshots without a video decoder: size and brightness of a JPEG, and whether two
//! pictures differ. Entry points: `size`, `luma`, `differs`.

use anyhow::{Context, Result};
use zune_jpeg::JpegDecoder;
use zune_jpeg::zune_core::bytestream::ZCursor;
use zune_jpeg::zune_core::colorspace::ColorSpace;
use zune_jpeg::zune_core::options::DecoderOptions;

/// Size `wait` compares pictures at: cheap for the device, small enough to hide noise.
pub const COMPARE_SIZE: (u32, u32) = (320, 200);
/// Brightness step that counts as a changed pixel; JPEG noise stays below it.
const PIXEL_STEP: u8 = 24;
/// Pixels that must change: one part in this many.
/// shortcut: a fixed limit, measured on rendered 1080p to 4K terminals (a blinking block cursor
/// changes up to 12 pixels, a new shell prompt at least 17, the limit is 14 at 320x180); make it
/// a tool argument if a real target's idle screen is busier.
const CHANGED_ONE_IN: usize = 4000;

pub fn size(jpeg: &[u8]) -> Result<(u32, u32)> {
    let mut d = JpegDecoder::new(ZCursor::new(jpeg));
    d.decode_headers().context("unreadable snapshot")?;
    let (w, h) = d.dimensions().context("snapshot has no size")?;
    Ok((u32::try_from(w)?, u32::try_from(h)?))
}

/// One brightness byte per pixel.
pub fn luma(jpeg: &[u8]) -> Result<Vec<u8>> {
    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::Luma);
    JpegDecoder::new_with_options(ZCursor::new(jpeg), options)
        .decode()
        .context("unreadable snapshot")
}

pub fn differs(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return true; // the resolution changed
    }
    let changed = a
        .iter()
        .zip(b)
        .filter(|(a, b)| a.abs_diff(**b) > PIXEL_STEP)
        .count();
    changed > a.len() / CHANGED_ONE_IN
}
