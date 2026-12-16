//! Scannable QR code rendering for Remote Control pairing (`remote-control.css:59-67`).
use crate::{layout, tokens};
use rune::{Color, El, Pixels, SurfaceFit, el};
use std::cell::RefCell;

const QR_BOX_PX: f32 = 180.0;
const QR_TARGET_RASTER_PX: usize = 360;
const QUIET_ZONE_MODULES: usize = 4;

struct CachedQr {
    size: usize,
    modules: Vec<bool>,
    pixels: Pixels,
}

thread_local! {
    static LAST_QR: RefCell<Option<CachedQr>> = const { RefCell::new(None) };
}

/// Render a boolean QR matrix (`size * size`, row-major, `true` = dark module) with a crisp
/// 4-module pure-white quiet zone (`#FFFFFF`) and pure-black modules (`#000000`), centered inside
/// a `180×180` bordered box matching Solid's `.remote-control-qr`.
pub fn code(size: usize, modules: &[bool], alt: &str) -> El {
    let t = tokens(layout::dark());
    let pixels = cached_pixels(size, modules);
    el().key("remote-control-qr")
        .self_center()
        .size(QR_BOX_PX, QR_BOX_PX)
        .border(1.0, t.color("border-base"))
        .fill(Color::WHITE)
        .pixels_fit(&pixels, SurfaceFit::Fit)
        .image_filter(rune::ImageFilter::Nearest)
        .role("img")
        .label(alt)
}

fn cached_pixels(size: usize, modules: &[bool]) -> Pixels {
    LAST_QR.with(|slot| {
        let mut guard = slot.borrow_mut();
        if let Some(cached) = guard.as_ref()
            && cached.size == size
            && cached.modules.as_slice() == modules
        {
            return cached.pixels.clone();
        }
        let (side, rgba) = rasterize_rgba(size, modules);
        let pixels = Pixels::new();
        if side > 0 {
            pixels.set(side, side, rgba);
        }
        *guard = Some(CachedQr {
            size,
            modules: modules.to_vec(),
            pixels: pixels.clone(),
        });
        pixels
    })
}

fn rasterize_rgba(size: usize, modules: &[bool]) -> (u32, Vec<u8>) {
    if size == 0 || modules.len() != size * size {
        return (0, Vec::new());
    }
    let total_modules = size + QUIET_ZONE_MODULES * 2;
    let scale = (QR_TARGET_RASTER_PX / total_modules).max(4);
    let side = total_modules * scale;
    let mut rgba = vec![255u8; side * side * 4];
    for my in 0..size {
        for mx in 0..size {
            if !modules[my * size + mx] {
                continue;
            }
            let x0 = (mx + QUIET_ZONE_MODULES) * scale;
            let y0 = (my + QUIET_ZONE_MODULES) * scale;
            for py in y0..y0 + scale {
                let row_offset = py * side * 4;
                for px in x0..x0 + scale {
                    let i = row_offset + px * 4;
                    rgba[i] = 0;
                    rgba[i + 1] = 0;
                    rgba[i + 2] = 0;
                    rgba[i + 3] = 255;
                }
            }
        }
    }
    (side as u32, rgba)
}

#[cfg(test)]
#[test]
fn qr_raster_has_white_quiet_zone_and_black_modules() {
    let size = 3;
    let modules = [true, false, true, false, true, false, true, false, true];
    let (side, rgba) = rasterize_rgba(size, &modules);
    let total_modules = size + QUIET_ZONE_MODULES * 2;
    let scale = (QR_TARGET_RASTER_PX / total_modules).max(4);
    assert_eq!(side as usize, total_modules * scale);
    assert_eq!(rgba.len(), (side as usize) * (side as usize) * 4);
    let pixel = |x: usize, y: usize| {
        let i = (y * side as usize + x) * 4;
        [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
    };
    // Quiet zone corners are pure white.
    assert_eq!(pixel(0, 0), [255, 255, 255, 255]);
    assert_eq!(
        pixel(side as usize - 1, side as usize - 1),
        [255, 255, 255, 255]
    );
    // Module (0, 0) is dark, module (1, 0) is light, center (1, 1) is dark.
    assert_eq!(
        pixel(QUIET_ZONE_MODULES * scale, QUIET_ZONE_MODULES * scale),
        [0, 0, 0, 255]
    );
    assert_eq!(
        pixel((QUIET_ZONE_MODULES + 1) * scale, QUIET_ZONE_MODULES * scale),
        [255, 255, 255, 255]
    );
    assert_eq!(
        pixel(
            (QUIET_ZONE_MODULES + 1) * scale,
            (QUIET_ZONE_MODULES + 1) * scale
        ),
        [0, 0, 0, 255]
    );
}
