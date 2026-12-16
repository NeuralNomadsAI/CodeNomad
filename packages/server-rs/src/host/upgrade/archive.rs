//! Safe extraction for standalone `codenomad-rs` server archives (`.tar.gz` and `.zip`).
//! Rejects path traversal (`..`), absolute paths, symlinks, hardlinks, special files,
//! and unbounded archive expansion.

use std::{
    fs::{self, OpenOptions},
    io::{self, Cursor, Read},
    path::{Component, Path, PathBuf},
};

use flate2::read::GzDecoder;

const MAX_UNPACKED_BYTES: u64 = 512 * 1024 * 1024;
const MAX_ENTRIES: usize = 20_000;
const MAX_EXTENDED_HEADER: usize = 64 * 1024;
const TAR_BLOCK: usize = 512;

pub(super) fn extract(archive_bytes: &[u8], is_zip: bool, dest: &Path) -> Result<(), String> {
    if dest.exists() {
        return Err("staging extract directory already exists".into());
    }
    fs::create_dir_all(dest).map_err(|e| format!("failed to create staging directory: {e}"))?;
    let res = if is_zip { extract_zip(archive_bytes, dest) } else { extract_tar_gz(archive_bytes, dest) };
    if res.is_err() {
        let _ = fs::remove_dir_all(dest);
    }
    res
}

fn validate_relative_path(raw: &str) -> Result<PathBuf, String> {
    let trimmed = raw.trim_start_matches("./");
    if trimmed.is_empty() || trimmed == "." {
        return Ok(PathBuf::new());
    }
    if trimmed.starts_with('/') || trimmed.starts_with('\\') || trimmed.contains('\0') {
        return Err(format!("archive entry uses forbidden absolute or NUL path: {raw}"));
    }
    let mut clean = PathBuf::new();
    for comp in Path::new(trimmed).components() {
        match comp {
            Component::Normal(part) => clean.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!("archive entry escapes target directory: {raw}"));
            }
        }
    }
    Ok(clean)
}

fn extract_zip(bytes: &[u8], dest: &Path) -> Result<(), String> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| format!("invalid zip archive: {e}"))?;
    if archive.len() > MAX_ENTRIES {
        return Err("zip archive exceeds maximum entry count".into());
    }
    let mut total = 0u64;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| format!("failed to read zip entry {i}: {e}"))?;
        let name = entry.name().map_err(|e| format!("invalid zip entry name: {e}"))?.into_owned();
        if entry.is_symlink() {
            return Err(format!("symlinks are forbidden in server archive: {name}"));
        }
        let rel = validate_relative_path(&name)?;
        if rel.as_os_str().is_empty() {
            continue;
        }
        let out_path = dest.join(&rel);
        if entry.is_dir() {
            fs::create_dir_all(&out_path).map_err(|e| format!("mkdir {}: {e}", rel.display()))?;
            continue;
        }
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
        }
        let mut out = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&out_path)
            .map_err(|e| format!("create {}: {e}", rel.display()))?;
        let written = copy_bounded(&mut entry, &mut out, MAX_UNPACKED_BYTES.saturating_sub(total))
            .map_err(|e| format!("extract {}: {e}", rel.display()))?;
        total = total.checked_add(written).filter(|n| *n <= MAX_UNPACKED_BYTES).ok_or("archive exceeds size limit")?;
        #[cfg(unix)]
        if let Some(mode) = entry.unix_mode() {
            use std::os::unix::fs::PermissionsExt;
            let perms = fs::Permissions::from_mode(mode & 0o777);
            let _ = fs::set_permissions(&out_path, perms);
        }
    }
    Ok(())
}

fn extract_tar_gz(bytes: &[u8], dest: &Path) -> Result<(), String> {
    let mut reader = GzDecoder::new(Cursor::new(bytes));
    let mut header = [0u8; TAR_BLOCK];
    let mut entries = 0usize;
    let mut total = 0u64;
    let mut next_long_name: Option<String> = None;
    let mut pax_path: Option<String> = None;
    let mut pax_size: Option<u64> = None;

    loop {
        if !read_exact_or_eof(&mut reader, &mut header).map_err(|e| format!("tar read error: {e}"))? {
            break;
        }
        if header.iter().all(|b| *b == 0) {
            break;
        }
        entries += 1;
        if entries > MAX_ENTRIES {
            return Err("tar archive exceeds maximum entry count".into());
        }
        verify_tar_checksum(&header)?;
        let raw_size = parse_tar_octal(&header[124..136])?;
        let mode = parse_tar_octal(&header[100..108])? as u32;
        let typeflag = header[156];

        if typeflag == b'L' {
            if raw_size > MAX_EXTENDED_HEADER as u64 {
                return Err("tar GNU longname header exceeds limit".into());
            }
            let pad = ((TAR_BLOCK as u64 - (raw_size % TAR_BLOCK as u64)) % TAR_BLOCK as u64) as usize;
            let mut data = vec![0u8; raw_size as usize];
            reader.read_exact(&mut data).map_err(|e| format!("tar longname read: {e}"))?;
            skip_bytes(&mut reader, pad)?;
            while data.last() == Some(&0) {
                data.pop();
            }
            next_long_name = Some(String::from_utf8(data).map_err(|_| "non-UTF-8 tar longname")?);
            continue;
        }
        if typeflag == b'x' || typeflag == b'g' {
            if raw_size > MAX_EXTENDED_HEADER as u64 {
                return Err("tar PAX header exceeds limit".into());
            }
            let pad = ((TAR_BLOCK as u64 - (raw_size % TAR_BLOCK as u64)) % TAR_BLOCK as u64) as usize;
            let mut data = vec![0u8; raw_size as usize];
            reader.read_exact(&mut data).map_err(|e| format!("tar PAX read: {e}"))?;
            skip_bytes(&mut reader, pad)?;
            if typeflag == b'x' {
                parse_pax_records(&data, &mut pax_path, &mut pax_size)?;
            }
            continue;
        }

        let size = pax_size.take().unwrap_or(raw_size);
        let pad = ((TAR_BLOCK as u64 - (size % TAR_BLOCK as u64)) % TAR_BLOCK as u64) as usize;
        let raw_name = if let Some(path) = pax_path.take() {
            next_long_name = None;
            path
        } else if let Some(path) = next_long_name.take() {
            path
        } else {
            parse_tar_name(&header)?
        };
        let rel = validate_relative_path(&raw_name)?;

        match typeflag {
            b'5' => {
                if size != 0 {
                    return Err("tar directory entry has non-zero payload".into());
                }
                if !rel.as_os_str().is_empty() {
                    fs::create_dir_all(dest.join(&rel)).map_err(|e| format!("mkdir {}: {e}", rel.display()))?;
                }
            }
            b'0' | 0 => {
                if rel.as_os_str().is_empty() {
                    return Err("tar regular file entry has empty path".into());
                }
                let out_path = dest.join(&rel);
                if let Some(parent) = out_path.parent() {
                    fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
                }
                let mut out = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&out_path)
                    .map_err(|e| format!("create {}: {e}", rel.display()))?;
                let remaining = MAX_UNPACKED_BYTES.saturating_sub(total);
                if size > remaining {
                    return Err("tar archive exceeds unpacked size limit".into());
                }
                let mut limited = reader.by_ref().take(size);
                let copied = io::copy(&mut limited, &mut out).map_err(|e| format!("write {}: {e}", rel.display()))?;
                if copied != size {
                    return Err(format!("truncated tar entry: {}", rel.display()));
                }
                total += copied;
                skip_bytes(&mut reader, pad)?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let perms = fs::Permissions::from_mode(mode & 0o777);
                    let _ = fs::set_permissions(&out_path, perms);
                }
                #[cfg(not(unix))]
                let _ = mode;
            }
            other => {
                return Err(format!("unsupported tar entry type '{}' for {}", other as char, raw_name));
            }
        }
    }
    Ok(())
}

fn copy_bounded(src: &mut impl Read, dst: &mut impl io::Write, limit: u64) -> io::Result<u64> {
    let mut limited = src.take(limit.saturating_add(1));
    let copied = io::copy(&mut limited, dst)?;
    if copied > limit {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "archive exceeds unpacked size limit"));
    }
    Ok(copied)
}

fn read_exact_or_eof(reader: &mut impl Read, buf: &mut [u8]) -> io::Result<bool> {
    let mut read = 0;
    while read < buf.len() {
        let n = reader.read(&mut buf[read..])?;
        if n == 0 {
            return if read == 0 {
                Ok(false)
            } else {
                Err(io::Error::new(io::ErrorKind::UnexpectedEof, "truncated tar header"))
            };
        }
        read += n;
    }
    Ok(true)
}

fn skip_bytes(reader: &mut impl Read, mut count: usize) -> Result<(), String> {
    let mut scratch = [0u8; 1024];
    while count > 0 {
        let step = count.min(scratch.len());
        reader.read_exact(&mut scratch[..step]).map_err(|e| format!("tar padding read error: {e}"))?;
        count -= step;
    }
    Ok(())
}

fn verify_tar_checksum(header: &[u8; TAR_BLOCK]) -> Result<(), String> {
    let expected = parse_tar_octal(&header[148..156])?;
    let sum: u64 =
        header.iter().enumerate().map(|(i, &b)| if (148..156).contains(&i) { b' ' as u64 } else { b as u64 }).sum();
    if sum != expected {
        return Err("tar header checksum mismatch".into());
    }
    Ok(())
}

fn parse_tar_octal(field: &[u8]) -> Result<u64, String> {
    let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
    let text = std::str::from_utf8(&field[..end]).map_err(|_| "invalid tar octal field")?.trim();
    if text.is_empty() {
        return Ok(0);
    }
    u64::from_str_radix(text, 8).map_err(|_| format!("invalid tar octal value: {text}"))
}

fn parse_tar_name(header: &[u8; TAR_BLOCK]) -> Result<String, String> {
    fn cstr(slice: &[u8]) -> Result<&str, String> {
        let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
        std::str::from_utf8(&slice[..end]).map_err(|_| "non-UTF-8 tar entry name".into())
    }
    let name = cstr(&header[0..100])?;
    let prefix = cstr(&header[345..500])?;
    Ok(if prefix.is_empty() { name.to_owned() } else { format!("{prefix}/{name}") })
}

fn parse_pax_records(data: &[u8], path: &mut Option<String>, size: &mut Option<u64>) -> Result<(), String> {
    let mut rest = data;
    while !rest.is_empty() {
        let Some(space) = rest.iter().position(|&b| b == b' ') else {
            return Err("malformed PAX record".into());
        };
        let len_str = std::str::from_utf8(&rest[..space]).map_err(|_| "invalid PAX length")?;
        let total_len: usize = len_str.parse().map_err(|_| "invalid PAX length")?;
        if total_len <= space + 1 || total_len > rest.len() {
            return Err("PAX record length out of bounds".into());
        }
        let body = &rest[space + 1..total_len];
        let record = body.strip_suffix(b"\n").unwrap_or(body);
        if let Some(value) = record.strip_prefix(b"path=") {
            *path = Some(std::str::from_utf8(value).map_err(|_| "non-UTF-8 PAX path")?.to_owned());
        } else if let Some(value) = record.strip_prefix(b"size=") {
            let text = std::str::from_utf8(value).map_err(|_| "non-UTF-8 PAX size")?;
            *size = Some(text.parse().map_err(|_| "invalid PAX size")?);
        }
        rest = &rest[total_len..];
    }
    Ok(())
}
