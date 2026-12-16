use rune::{Image, ImageCache, ImageLimits};
use rune_theme_codenomad::attachment;

/// Upper bound for offscreen decoded transcript image footprint (and single multi-frame animations).
pub(super) const DECODED_BUDGET: usize = 24 * 1024 * 1024;

/// Maximum pixel edge for compact 20×20 attachment-chip thumbnails (crisp up to 3× HiDPI).
pub(super) const THUMBNAIL_MAX_EDGE: f32 = 64.0;

/// Decode limits shared by transcript pictures: release CPU pixel pyramids after GPU upload for
/// still images while leaving multi-frame animations and CPU/headless renderers intact.
pub(super) fn picture_limits() -> ImageLimits {
    ImageLimits::default().with_gpu_only(true)
}

pub(super) fn picture_cache(wake: &rune::Waker) -> ImageCache {
    ImageCache::new(wake.clone()).with_default_limits(picture_limits())
}

fn mipmap_pixels(mut w: usize, mut h: usize) -> usize {
    let mut pixels = w.saturating_mul(h);
    while w > 1 || h > 1 {
        w = (w / 2).max(1);
        h = (h / 2).max(1);
        pixels = pixels.saturating_add(w.saturating_mul(h));
    }
    pixels
}

pub(super) fn decoded_bytes_for(width: u32, height: u32, frames: usize) -> usize {
    mipmap_pixels(width as usize, height as usize)
        .saturating_mul(4)
        .saturating_mul(frames.max(1))
}

pub(super) fn decoded_bytes(image: &Image, frames: usize) -> usize {
    attachment::decoded_size(image).map_or(0, |[w, h]| decoded_bytes_for(w, h, frames))
}

pub(super) fn encoded_frame_count(bytes: &[u8]) -> usize {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return apng_frame_count(bytes);
    }
    if cfg!(target_arch = "wasm32") {
        return 1;
    }
    encoded_frame_count_native(bytes)
}

pub(super) fn encoded_frame_count_native(bytes: &[u8]) -> usize {
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return gif_frame_count(bytes);
    }
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return apng_frame_count(bytes);
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return webp_frame_count(bytes);
    }
    1
}

fn encoded_animation_dimensions(bytes: &[u8]) -> Option<[u32; 2]> {
    if (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) && bytes.len() >= 10 {
        let w = u16::from_le_bytes([bytes[6], bytes[7]]) as u32;
        let h = u16::from_le_bytes([bytes[8], bytes[9]]) as u32;
        return Some([w, h]);
    }
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        && bytes.get(12..16) == Some(b"IHDR")
        && bytes.len() >= 24
    {
        let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        return Some([w, h]);
    }
    if bytes.len() >= 30
        && &bytes[0..4] == b"RIFF"
        && &bytes[8..12] == b"WEBP"
        && &bytes[12..16] == b"VP8X"
    {
        let w = (bytes[24] as u32 | ((bytes[25] as u32) << 8) | ((bytes[26] as u32) << 16)) + 1;
        let h = (bytes[27] as u32 | ((bytes[28] as u32) << 8) | ((bytes[29] as u32) << 16)) + 1;
        return Some([w, h]);
    }
    None
}

pub(super) fn animated_within_budget(bytes: &[u8], frames: usize) -> bool {
    if frames <= 1 {
        return true;
    }
    encoded_animation_dimensions(bytes)
        .is_none_or(|[w, h]| decoded_bytes_for(w, h, frames) <= DECODED_BUDGET)
}

fn skip_gif_subblocks(bytes: &[u8], mut pos: usize) -> Option<usize> {
    loop {
        let len = *bytes.get(pos)? as usize;
        pos += 1;
        if len == 0 {
            return Some(pos);
        }
        pos = pos.checked_add(len)?;
        if pos > bytes.len() {
            return None;
        }
    }
}

fn gif_frame_count(bytes: &[u8]) -> usize {
    let Some(&packed) = bytes.get(10) else {
        return 1;
    };
    let mut pos = 13usize;
    if packed & 0x80 != 0 {
        let table = 3usize << ((packed & 0x07) + 1);
        pos = pos.saturating_add(table);
    }
    let mut frames = 0usize;
    while let Some(&introducer) = bytes.get(pos) {
        match introducer {
            0x2C => {
                frames += 1;
                let Some(&img_packed) = bytes.get(pos + 9) else {
                    break;
                };
                pos += 10;
                if img_packed & 0x80 != 0 {
                    let table = 3usize << ((img_packed & 0x07) + 1);
                    pos = pos.saturating_add(table);
                }
                // Skip LZW minimum code size byte, then compressed data sub-blocks.
                pos = pos.saturating_add(1);
                let Some(next) = skip_gif_subblocks(bytes, pos) else {
                    break;
                };
                pos = next;
            }
            0x21 => {
                pos = pos.saturating_add(2);
                let Some(next) = skip_gif_subblocks(bytes, pos) else {
                    break;
                };
                pos = next;
            }
            0x3B => break,
            _ => break,
        }
    }
    frames.max(1)
}

fn apng_frame_count(bytes: &[u8]) -> usize {
    let mut pos = 8usize;
    while let Some(header) = bytes.get(pos..pos + 8) {
        let len = u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as usize;
        let kind = &header[4..8];
        let data_start = pos + 8;
        let Some(next) = data_start
            .checked_add(len)
            .and_then(|end| end.checked_add(4))
        else {
            break;
        };
        if next > bytes.len() {
            break;
        }
        if kind == b"acTL" && len >= 4 {
            let count = u32::from_be_bytes([
                bytes[data_start],
                bytes[data_start + 1],
                bytes[data_start + 2],
                bytes[data_start + 3],
            ]) as usize;
            return count.max(1);
        }
        if kind == b"IDAT" || kind == b"IEND" {
            break;
        }
        pos = next;
    }
    1
}

fn webp_frame_count(bytes: &[u8]) -> usize {
    let mut pos = 12usize;
    let mut frames = 0usize;
    while let Some(header) = bytes.get(pos..pos + 8) {
        let kind = &header[0..4];
        let len = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
        let padded = len.saturating_add(len & 1);
        let Some(next) = (pos + 8).checked_add(padded) else {
            break;
        };
        if kind == b"ANMF" {
            frames += 1;
        }
        if next > bytes.len() {
            break;
        }
        pos = next;
    }
    frames.max(1)
}
