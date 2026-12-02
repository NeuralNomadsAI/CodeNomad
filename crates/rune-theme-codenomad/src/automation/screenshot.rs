use super::SCREENSHOT_BYTES;
use rune::render::write_png;
use std::{
    fs::DirBuilder,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

/// Convert raw GPU offscreen pixels (`Rgba8Unorm*`, `Bgra8Unorm*`, `Rgba16Float`, `Rgb10a2Unorm`)
/// into tightly packed 8-bit sRGB RGBA bytes for PNG encoding.
pub fn pixels_to_rgba8(
    raw: &[u8],
    width: u32,
    height: u32,
    format_debug: &str,
) -> Result<Vec<u8>, String> {
    let pixel_count = (width as usize)
        .checked_mul(height as usize)
        .filter(|&n| n > 0)
        .ok_or_else(|| "Screenshot dimensions are invalid".to_owned())?;

    if format_debug.starts_with("Rgba8") {
        let expected = pixel_count
            .checked_mul(4)
            .ok_or_else(|| "Screenshot size overflow".to_owned())?;
        if raw.len() < expected {
            return Err("Screenshot buffer shorter than expected RGBA8 size".to_owned());
        }
        return Ok(raw[..expected].to_vec());
    }

    if format_debug.starts_with("Bgra8") {
        let expected = pixel_count
            .checked_mul(4)
            .ok_or_else(|| "Screenshot size overflow".to_owned())?;
        if raw.len() < expected {
            return Err("Screenshot buffer shorter than expected BGRA8 size".to_owned());
        }
        let mut out = raw[..expected].to_vec();
        for px in out.as_chunks_mut::<4>().0 {
            px.swap(0, 2);
        }
        return Ok(out);
    }

    if format_debug == "Rgba16Float" {
        let expected = pixel_count
            .checked_mul(8)
            .ok_or_else(|| "Screenshot size overflow".to_owned())?;
        if raw.len() < expected {
            return Err("Screenshot buffer shorter than expected Rgba16Float size".to_owned());
        }
        let mut out = Vec::with_capacity(pixel_count * 4);
        for px in raw[..expected].as_chunks::<8>().0 {
            let r = linear_to_srgb_u8(f16_to_f32(u16::from_le_bytes([px[0], px[1]])));
            let g = linear_to_srgb_u8(f16_to_f32(u16::from_le_bytes([px[2], px[3]])));
            let b = linear_to_srgb_u8(f16_to_f32(u16::from_le_bytes([px[4], px[5]])));
            let a = (f16_to_f32(u16::from_le_bytes([px[6], px[7]])).clamp(0.0, 1.0) * 255.0).round()
                as u8;
            out.extend_from_slice(&[r, g, b, a]);
        }
        return Ok(out);
    }

    if format_debug == "Rgb10a2Unorm" {
        let expected = pixel_count
            .checked_mul(4)
            .ok_or_else(|| "Screenshot size overflow".to_owned())?;
        if raw.len() < expected {
            return Err("Screenshot buffer shorter than expected Rgb10a2Unorm size".to_owned());
        }
        let mut out = Vec::with_capacity(pixel_count * 4);
        for px in raw[..expected].as_chunks::<4>().0 {
            let word = u32::from_le_bytes(*px);
            let r = ((word & 0x3ff) * 255 / 1023) as u8;
            let g = (((word >> 10) & 0x3ff) * 255 / 1023) as u8;
            let b = (((word >> 20) & 0x3ff) * 255 / 1023) as u8;
            let a = (((word >> 30) & 0x3) * 85) as u8;
            out.extend_from_slice(&[r, g, b, a]);
        }
        return Ok(out);
    }

    Err(format!(
        "Unsupported window surface format for screenshot: {format_debug}"
    ))
}

fn f16_to_f32(bits: u16) -> f32 {
    let sign = u32::from((bits >> 15) & 1) << 31;
    let exp = u32::from((bits >> 10) & 0x1f);
    let frac = u32::from(bits & 0x3ff);
    let f32_bits = if exp == 0 {
        if frac == 0 {
            sign
        } else {
            let mut m = frac;
            let mut e: i32 = -14;
            while (m & 0x400) == 0 {
                m <<= 1;
                e -= 1;
            }
            m &= 0x3ff;
            sign | (((e + 127) as u32) << 23) | (m << 13)
        }
    } else if exp == 31 {
        sign | (0xff << 23) | (frac << 13)
    } else {
        sign | ((exp + 112) << 23) | (frac << 13)
    };
    f32::from_bits(f32_bits)
}

fn linear_to_srgb_u8(linear: f32) -> u8 {
    let clamped = linear.clamp(0.0, 1.0);
    let srgb = if clamped <= 0.003_130_8 {
        clamped * 12.92
    } else {
        1.055 * clamped.powf(1.0 / 2.4) - 0.055
    };
    (srgb.clamp(0.0, 1.0) * 255.0).round() as u8
}

struct PrivateShotDir {
    dir: PathBuf,
    file: PathBuf,
}

impl PrivateShotDir {
    fn create() -> Result<Self, String> {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let root = std::env::temp_dir();
        let pid = std::process::id();
        for _ in 0..8 {
            let seq = SEQ.fetch_add(1, Ordering::Relaxed);
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let dir = root.join(format!("codenomad-rune-shot-{pid}-{nanos:x}-{seq}"));
            let builder = DirBuilder::new();
            #[cfg(unix)]
            let builder = {
                use std::os::unix::fs::DirBuilderExt;
                let mut builder = builder;
                builder.mode(0o700);
                builder
            };
            match builder.create(&dir) {
                Ok(()) => {
                    let file = dir.join("frame.png");
                    return Ok(Self { dir, file });
                }
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) => {
                    return Err(format!(
                        "Failed to create private screenshot directory: {err}"
                    ));
                }
            }
        }
        Err("Failed to allocate unique private screenshot directory".to_owned())
    }
}

impl Drop for PrivateShotDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.file);
        let _ = std::fs::remove_dir(&self.dir);
    }
}

/// Encode tightly packed RGBA8 pixels as a compressed PNG using Rune's built-in PNG encoder
/// inside a freshly created private directory (never following a pre-existing symlink), enforcing
/// the 5 MiB screenshot payload ceiling.
pub fn encode_png_bytes(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let private = PrivateShotDir::create()?;
    write_png(&private.file, width, height, rgba)
        .map_err(|err| format!("Failed to encode screenshot PNG: {err}"))?;
    let bytes = std::fs::read(&private.file)
        .map_err(|err| format!("Failed to read screenshot PNG: {err}"))?;
    if bytes.len() > SCREENSHOT_BYTES {
        return Err(format!("Screenshot exceeds {SCREENSHOT_BYTES} byte limit"));
    }
    Ok(bytes)
}
