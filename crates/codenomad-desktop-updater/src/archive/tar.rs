use std::io;

use crate::UpdateError;

pub(super) const TAR_BLOCK: usize = 512;

pub(super) fn read_tar_block(
    reader: &mut impl io::Read,
    buf: &mut [u8; TAR_BLOCK],
) -> Result<bool, UpdateError> {
    let mut read_total = 0;
    while read_total < TAR_BLOCK {
        let n = reader
            .read(&mut buf[read_total..])
            .map_err(|err| tar_io_err("failed reading tar header", err))?;
        if n == 0 {
            if read_total == 0 {
                return Ok(false);
            }
            return Err(UpdateError::InvalidInstallOption {
                reason: "truncated tar header block".into(),
            });
        }
        read_total += n;
    }
    Ok(true)
}

pub(super) fn verify_tar_checksum(header: &[u8; TAR_BLOCK]) -> Result<(), UpdateError> {
    let expected = parse_tar_octal(&header[148..156])?;
    let mut actual: u64 = 0;
    for (idx, &byte) in header.iter().enumerate() {
        actual += if (148..156).contains(&idx) {
            b' ' as u64
        } else {
            byte as u64
        };
    }
    if actual != expected {
        return Err(UpdateError::InvalidInstallOption {
            reason: "tar header checksum mismatch".into(),
        });
    }
    Ok(())
}

pub(super) fn parse_tar_octal(field: &[u8]) -> Result<u64, UpdateError> {
    let text = std::str::from_utf8(field)
        .map_err(|_| UpdateError::InvalidInstallOption {
            reason: "non-ASCII tar numeric field".into(),
        })?
        .trim_matches(|c: char| c == '\0' || c == ' ');
    if text.is_empty() {
        return Ok(0);
    }
    u64::from_str_radix(text, 8).map_err(|_| UpdateError::InvalidInstallOption {
        reason: format!("invalid tar octal value: {text:?}"),
    })
}

pub(super) fn parse_cstr(field: &[u8]) -> String {
    let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
    String::from_utf8_lossy(&field[..end]).into_owned()
}

pub(super) fn parse_ustar_path(header: &[u8; TAR_BLOCK]) -> String {
    let name = parse_cstr(&header[0..100]);
    let prefix = parse_cstr(&header[345..500]);
    if prefix.is_empty() {
        name
    } else {
        format!("{prefix}/{name}")
    }
}

pub(super) fn trim_nul_utf8(bytes: &[u8]) -> Result<String, UpdateError> {
    let trimmed = bytes.strip_suffix(b"\0").unwrap_or(bytes);
    String::from_utf8(trimmed.to_vec()).map_err(|_| UpdateError::InvalidInstallOption {
        reason: "non-UTF-8 tar extended path".into(),
    })
}

pub(super) fn parse_pax_records(
    data: &[u8],
    path: &mut Option<String>,
    linkpath: &mut Option<String>,
    size: &mut Option<u64>,
) -> Result<(), UpdateError> {
    let mut cursor = data;
    while !cursor.is_empty() {
        let Some(space) = cursor.iter().position(|&b| b == b' ') else {
            return Err(UpdateError::InvalidInstallOption {
                reason: "malformed PAX extended header".into(),
            });
        };
        let len_str = std::str::from_utf8(&cursor[..space]).map_err(|_| {
            UpdateError::InvalidInstallOption {
                reason: "non-ASCII PAX record length".into(),
            }
        })?;
        let record_len: usize = len_str
            .parse()
            .map_err(|_| UpdateError::InvalidInstallOption {
                reason: "invalid PAX record length".into(),
            })?;
        if record_len <= space + 1 || record_len > cursor.len() {
            return Err(UpdateError::InvalidInstallOption {
                reason: "PAX record length out of bounds".into(),
            });
        }
        let record = &cursor[space + 1..record_len];
        let body = record.strip_suffix(b"\n").unwrap_or(record);
        if let Some(eq) = body.iter().position(|&b| b == b'=') {
            let key = &body[..eq];
            let raw_val = &body[eq + 1..];
            // Only decode keys we consume: macOS `SCHILY.xattr.*` (e.g. `com.apple.provenance`)
            // and other extended metadata routinely carry arbitrary non-UTF-8 binary values.
            match key {
                b"path" => {
                    let val = std::str::from_utf8(raw_val).map_err(|_| {
                        UpdateError::InvalidInstallOption {
                            reason: "non-UTF-8 PAX path".into(),
                        }
                    })?;
                    *path = Some(val.to_string());
                }
                b"linkpath" => {
                    let val = std::str::from_utf8(raw_val).map_err(|_| {
                        UpdateError::InvalidInstallOption {
                            reason: "non-UTF-8 PAX linkpath".into(),
                        }
                    })?;
                    *linkpath = Some(val.to_string());
                }
                b"size" => {
                    let val = std::str::from_utf8(raw_val).map_err(|_| {
                        UpdateError::InvalidInstallOption {
                            reason: "non-UTF-8 PAX size".into(),
                        }
                    })?;
                    *size = Some(val.parse::<u64>().map_err(|_| {
                        UpdateError::InvalidInstallOption {
                            reason: "invalid PAX size".into(),
                        }
                    })?);
                }
                _ => {}
            }
        }
        cursor = &cursor[record_len..];
    }
    Ok(())
}

pub(super) fn copy_exact_bytes(
    reader: &mut impl io::Read,
    writer: &mut impl io::Write,
    mut remaining: u64,
) -> Result<(), UpdateError> {
    let mut buf = [0u8; 16 * 1024];
    while remaining > 0 {
        let want = (remaining as usize).min(buf.len());
        let n = reader
            .read(&mut buf[..want])
            .map_err(|err| tar_io_err("failed reading tar file payload", err))?;
        if n == 0 {
            return Err(UpdateError::InvalidInstallOption {
                reason: "unexpected EOF inside tar file entry".into(),
            });
        }
        writer
            .write_all(&buf[..n])
            .map_err(|err| tar_io_err("failed writing extracted file", err))?;
        remaining -= n as u64;
    }
    Ok(())
}

pub(super) fn skip_tar_padding(reader: &mut impl io::Read, size: u64) -> Result<(), UpdateError> {
    let rem = (size % TAR_BLOCK as u64) as usize;
    if rem == 0 {
        return Ok(());
    }
    let pad = TAR_BLOCK - rem;
    let mut discard = [0u8; TAR_BLOCK];
    reader
        .read_exact(&mut discard[..pad])
        .map_err(|err| tar_io_err("truncated tar entry padding", err))
}

pub(super) fn tar_io_err(msg: &str, err: io::Error) -> UpdateError {
    UpdateError::Io {
        reason: format!("{msg}: {err}"),
    }
}
