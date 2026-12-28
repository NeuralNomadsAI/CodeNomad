use super::*;

#[test]
fn native_animated_avif_follows_codec_availability_keeps_fallback_and_refuses_oversized_tracks() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let encoded = include_str!("../../../fixtures/animated-32.avif.b64").trim();
    let mut native = STANDARD.decode(encoded).unwrap();
    let source = PictureSource::Inline(encoded.into());
    let bytes = crate::platform::block_on(source.bytes(None, "image/avif")).unwrap();
    let cache = ImageCache::new(Arc::new(|| {}));
    let image = cache.load(bytes.as_slice());
    if attachment::avif_sequences_available() {
        assert_eq!(image.wait().ok(), Some([32, 32]));
        assert_eq!(attachment::decoded_size(&image), Some([32, 32]));
    } else {
        assert!(image.wait().is_err());
        assert!(attachment::decoded_size(&image).is_none());
    }
    // Keep decode-failure fallback coverage even when native animated AVIF is available.
    let mut corrupt = native.clone();
    let mdat = corrupt
        .windows(4)
        .position(|bytes| bytes == b"mdat")
        .unwrap()
        + 4;
    for byte in &mut corrupt[mdat..] {
        *byte = 0xff;
    }
    let corrupt_source = PictureSource::Inline(STANDARD.encode(&corrupt).into());
    let corrupt_bytes =
        crate::platform::block_on(corrupt_source.bytes(None, "image/avif")).unwrap();
    let corrupt_image = cache.load(corrupt_bytes.as_slice());
    assert!(corrupt_image.wait().is_err());
    assert!(attachment::decoded_size(&corrupt_image).is_none());

    let width = native
        .windows(4)
        .position(|bytes| bytes == b"tkhd")
        .unwrap()
        + 4
        + 88;
    native[width..width + 4].copy_from_slice(&(8193_u32 << 16).to_be_bytes());
    let oversized = PictureSource::Inline(STANDARD.encode(native).into());
    assert!(crate::platform::block_on(oversized.bytes(None, "image/avif")).is_err());
}
