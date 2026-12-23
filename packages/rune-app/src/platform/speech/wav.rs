//! Canonical 16 kHz mono signed 16-bit LE WAV encoding/validation (shared by Hex and API STT)
//! and general RIFF/WAVE PCM16 parsing for direct native TTS playback.

pub const PCM_RATE: u32 = 16_000;
pub const MAX_RECORDING_SECONDS: usize = 120;
pub const MAX_WAV_BYTES: usize = 44 + (PCM_RATE as usize) * 2 * MAX_RECORDING_SECONDS;

/// Canonical 16 kHz mono 16-bit LE silence sample (1 sample = 2 bytes), matching Tauri's Hex prewarm.
#[cfg(not(target_arch = "wasm32"))]
pub const HEX_PREWARM_SILENCE: &[u8] =
    b"RIFF\x26\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x80\x3e\0\0\x00\x7d\0\0\x02\0\x10\0data\x02\0\0\0\0\0";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedPcmWav {
    pub sample_rate: u32,
    pub channels: u16,
    pub pcm: Vec<u8>,
}

/// Wraps signed 16-bit LE 16 kHz mono PCM bytes in a canonical 44-byte RIFF/WAVE container.
#[cfg(test)]
pub fn encode_mono_s16le_wav(pcm: &[u8]) -> Option<Vec<u8>> {
    encode_mono_s16le_wav_at(pcm, PCM_RATE)
}

/// Wraps a recording, signed 16-bit LE mono PCM at `sample_rate` Hz, within the recording limit.
pub fn encode_mono_s16le_wav_at(pcm: &[u8], sample_rate: u32) -> Option<Vec<u8>> {
    if 44 + (pcm.len() & !1) > MAX_WAV_BYTES {
        return None;
    }
    wrap_mono_s16le(pcm, sample_rate)
}

/// Wraps signed 16-bit LE mono PCM bytes at `sample_rate` Hz in a 44-byte RIFF/WAVE container.
pub fn wrap_mono_s16le(pcm: &[u8], sample_rate: u32) -> Option<Vec<u8>> {
    let data_len = pcm.len() & !1;
    if sample_rate == 0 || data_len == 0 {
        return None;
    }
    let byte_rate = sample_rate.checked_mul(2)?;
    let data_u32 = u32::try_from(data_len).ok()?;
    let mut wav = Vec::with_capacity(44 + data_len);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_u32).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&[16, 0, 0, 0, 1, 0, 1, 0]);
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&byte_rate.to_le_bytes());
    wav.extend_from_slice(b"\x02\0\x10\0data");
    wav.extend_from_slice(&data_u32.to_le_bytes());
    wav.extend_from_slice(&pcm[..data_len]);
    Some(wav)
}

/// Validates a canonical 44-byte header 16 kHz mono 16-bit PCM WAV matching Tauri's `decode_wav`.
#[cfg(any(not(target_arch = "wasm32"), test))]
pub fn is_canonical_mono_s16le_wav(wav: &[u8]) -> bool {
    if wav.len() <= 44 || wav.len() > MAX_WAV_BYTES || !wav.len().is_multiple_of(2) {
        return false;
    }
    let u16_at = |i| u16::from_le_bytes([wav[i], wav[i + 1]]);
    let u32_at = |i| u32::from_le_bytes([wav[i], wav[i + 1], wav[i + 2], wav[i + 3]]);
    &wav[..4] == b"RIFF"
        && u32_at(4) as usize == wav.len() - 8
        && &wav[8..16] == b"WAVEfmt "
        && u32_at(16) == 16
        && u16_at(20) == 1
        && u16_at(22) == 1
        && u32_at(24) == PCM_RATE
        && u32_at(28) == PCM_RATE * 2
        && u16_at(32) == 2
        && u16_at(34) == 16
        && &wav[36..40] == b"data"
        && u32_at(40) as usize == wav.len() - 44
}

/// Parses an uncompressed 16-bit PCM RIFF/WAVE file (any sample rate, 1..=8 channels, arbitrary chunk order).
pub fn parse_pcm16_wav(bytes: &[u8]) -> Option<ParsedPcmWav> {
    if bytes.len() < 12 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return None;
    }
    let mut offset = 12usize;
    let mut fmt: Option<(u32, u16)> = None;
    let mut pcm: Option<Vec<u8>> = None;

    // A streamed WAV declares 0xFFFFFFFF as its data size: saturate on 32-bit targets.
    while bytes.len().saturating_sub(offset) >= 8 {
        let id = &bytes[offset..offset + 4];
        let size = u32::from_le_bytes([
            bytes[offset + 4],
            bytes[offset + 5],
            bytes[offset + 6],
            bytes[offset + 7],
        ]) as usize;
        offset += 8;
        let end = offset.saturating_add(size).min(bytes.len());
        if id == b"fmt " && end - offset >= 16 {
            let chunk = &bytes[offset..end];
            let format_tag = u16::from_le_bytes([chunk[0], chunk[1]]);
            let channels = u16::from_le_bytes([chunk[2], chunk[3]]);
            let sample_rate = u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
            let bits_per_sample = u16::from_le_bytes([chunk[14], chunk[15]]);
            if format_tag != 1
                || !(1..=8).contains(&channels)
                || sample_rate == 0
                || bits_per_sample != 16
            {
                return None;
            }
            fmt = Some((sample_rate, channels));
        } else if id == b"data" && end > offset {
            pcm = Some(bytes[offset..end].to_vec());
        }
        offset = offset.saturating_add(size).saturating_add(size % 2);
    }

    let (sample_rate, channels) = fmt?;
    let pcm = pcm.filter(|d| d.len() >= usize::from(channels) * 2)?;
    Some(ParsedPcmWav {
        sample_rate,
        channels,
        pcm,
    })
}

/// Mono PCM16 at `to` Hz from the first channel of PCM16 at `from` Hz, by linear interpolation.
pub fn resample_mono(pcm: &[u8], channels: u16, from: u32, to: u32) -> Vec<u8> {
    let samples: Vec<i64> = pcm
        .chunks_exact(2 * usize::from(channels.max(1)))
        .map(|frame| i64::from(i16::from_le_bytes([frame[0], frame[1]])))
        .collect();
    let (from, to) = (u64::from(from.max(1)), u64::from(to.max(1)));
    let len = samples.len() as u64 * to / from;
    (0..len)
        .flat_map(|i| {
            let at = i * from;
            let index = (at / to) as usize;
            let next = samples.get(index + 1).unwrap_or(&samples[index]);
            let step = (next - samples[index]) * (at % to) as i64 / to as i64;
            ((samples[index] + step) as i16).to_le_bytes()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_validate_and_parse_round_trip() {
        let samples = vec![0x10u8, 0x00, 0x20, 0x00, 0x30, 0x00];
        let wav = encode_mono_s16le_wav(&samples).unwrap();
        assert!(is_canonical_mono_s16le_wav(&wav));
        assert!(is_canonical_mono_s16le_wav(HEX_PREWARM_SILENCE));

        let parsed = parse_pcm16_wav(&wav).unwrap();
        assert_eq!(parsed.sample_rate, 16_000);
        assert_eq!(parsed.channels, 1);
        assert_eq!(parsed.pcm, samples);

        let mut broken = wav.clone();
        broken[22] = 2; // stereo is not canonical mono
        assert!(!is_canonical_mono_s16le_wav(&broken));
        assert!(encode_mono_s16le_wav(&[]).is_none());
    }
}
