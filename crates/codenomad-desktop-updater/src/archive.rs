//! Pure-Rust fail-closed `.app.tar.gz` extraction, macOS bundle atomic swap/rollback,
//! and Linux AppImage atomic replacement (`#![forbid(unsafe_code)]`).

use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions},
    io::{self, Read as _, Write as _},
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use flate2::read::GzDecoder;

use super::{UpdateError, stage::validate_plain_absolute_path};

/// Maximum unpacked size for a macOS `.app.tar.gz` update bundle (1 GiB).
pub const DEFAULT_MAX_UNPACKED_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_EXTENDED_HEADER_BYTES: usize = 64 * 1024;
const MAX_TAR_ENTRIES: usize = 100_000;
const MAX_SYMLINK_CHAIN_DEPTH: usize = 16;
const TAR_BLOCK: usize = 512;

static SWAP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Resolves `<App>.app` when `exe` sits at `<App>.app/Contents/MacOS/<binary>`.
pub fn macos_app_bundle_from_exe(exe: &Path) -> Option<PathBuf> {
    let macos_dir = exe.parent()?;
    if macos_dir.file_name()?.to_str()? != "MacOS" {
        return None;
    }
    let contents_dir = macos_dir.parent()?;
    if contents_dir.file_name()?.to_str()? != "Contents" {
        return None;
    }
    let app_dir = contents_dir.parent()?;
    let name = app_dir.file_name()?.to_str()?;
    if name.len() > 4 && name.ends_with(".app") {
        Some(app_dir.to_path_buf())
    } else {
        None
    }
}

/// Requires a plain absolute path to a regular file inside a real parent directory.
/// Linux also requires at least one execute bit, as for AppImage relaunch.
pub fn validate_linux_appimage_target(path: &Path) -> Result<PathBuf, UpdateError> {
    validate_plain_absolute_path(path, "APPIMAGE")?;
    let meta = fs::symlink_metadata(path).map_err(|err| UpdateError::InvalidInstallOption {
        reason: format!("AppImage path is unavailable: {err}"),
    })?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return Err(UpdateError::InvalidInstallOption {
            reason: "APPIMAGE must point to a regular file, not a symlink or directory".into(),
        });
    }
    #[cfg(target_os = "linux")]
    if std::os::unix::fs::MetadataExt::mode(&meta) & 0o111 == 0 {
        return Err(UpdateError::InvalidInstallOption {
            reason: "APPIMAGE must be executable".into(),
        });
    }
    let Some(parent) = path.parent() else {
        return Err(UpdateError::InvalidInstallOption {
            reason: "APPIMAGE must have a parent directory".into(),
        });
    };
    let parent_meta =
        fs::symlink_metadata(parent).map_err(|err| UpdateError::InvalidInstallOption {
            reason: format!("APPIMAGE parent directory is unavailable: {err}"),
        })?;
    if parent_meta.file_type().is_symlink() || !parent_meta.file_type().is_dir() {
        return Err(UpdateError::InvalidInstallOption {
            reason: "APPIMAGE parent must be a real directory".into(),
        });
    }
    Ok(path.to_path_buf())
}

/// Probes whether `dir` is a real writable directory without leaving stray files behind.
pub fn directory_is_writable(dir: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(dir) else {
        return false;
    };
    if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
        return false;
    }
    let probe = unique_sibling_path(dir, ".codenomad-rune-write-probe", "");
    match OpenOptions::new().write(true).create_new(true).open(&probe) {
        Ok(file) => {
            drop(file);
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// Extracts a verified `.app.tar.gz` into `extract_dir` (which must not exist yet),
/// enforcing a single `.app` root, rejecting `..`, absolute paths, escaping symlinks,
/// hardlinks, special files, and unpacked byte overflow.
pub fn extract_macos_app_bundle(
    archive_path: &Path,
    extract_dir: &Path,
    max_unpacked_bytes: u64,
) -> Result<PathBuf, UpdateError> {
    validate_plain_absolute_path(extract_dir, "extract_dir")?;
    fs::create_dir(extract_dir).map_err(|err| UpdateError::Io {
        reason: format!("failed to create extraction directory: {err}"),
    })?;

    let result = extract_inner(archive_path, extract_dir, max_unpacked_bytes);
    if result.is_err() {
        let _ = fs::remove_dir_all(extract_dir);
    }
    result
}

fn extract_inner(
    archive_path: &Path,
    extract_dir: &Path,
    max_unpacked_bytes: u64,
) -> Result<PathBuf, UpdateError> {
    let file = File::open(archive_path).map_err(|err| UpdateError::Io {
        reason: format!("failed to open archive: {err}"),
    })?;
    let mut reader = GzDecoder::new(file);
    let mut app_root: Option<String> = None;
    let mut total_unpacked: u64 = 0;
    let mut entry_count: usize = 0;
    let mut symlinks: HashMap<Vec<String>, String> = HashMap::new();
    let mut pending_pax_path: Option<String> = None;
    let mut pending_pax_link: Option<String> = None;
    let mut pending_pax_size: Option<u64> = None;
    let mut pending_gnu_name: Option<String> = None;
    let mut pending_gnu_link: Option<String> = None;

    let mut header = [0u8; TAR_BLOCK];
    loop {
        if !read_tar_block(&mut reader, &mut header)? {
            break;
        }
        if header.iter().all(|&b| b == 0) {
            break;
        }
        entry_count += 1;
        if entry_count > MAX_TAR_ENTRIES {
            return Err(UpdateError::InvalidInstallOption {
                reason: format!("archive exceeds maximum entry count ({MAX_TAR_ENTRIES})"),
            });
        }
        verify_tar_checksum(&header)?;
        let typeflag = header[156];
        let raw_size = parse_tar_octal(&header[124..136])?;
        let mode = parse_tar_octal(&header[100..108]).unwrap_or(0o644) as u32;

        if typeflag == b'x' || typeflag == b'g' || typeflag == b'L' || typeflag == b'K' {
            if raw_size > MAX_EXTENDED_HEADER_BYTES as u64 {
                return Err(UpdateError::InvalidInstallOption {
                    reason: "tar extended header exceeds size limit".into(),
                });
            }
            let mut data = vec![0u8; raw_size as usize];
            reader
                .read_exact(&mut data)
                .map_err(|err| tar_io_err("truncated tar extended header", err))?;
            skip_tar_padding(&mut reader, raw_size)?;
            match typeflag {
                b'x' => parse_pax_records(
                    &data,
                    &mut pending_pax_path,
                    &mut pending_pax_link,
                    &mut pending_pax_size,
                )?,
                b'g' => {}
                b'L' => pending_gnu_name = Some(trim_nul_utf8(&data)?),
                b'K' => pending_gnu_link = Some(trim_nul_utf8(&data)?),
                _ => {}
            }
            continue;
        }

        let size = pending_pax_size.take().unwrap_or(raw_size);
        let raw_path = pending_pax_path
            .take()
            .or_else(|| pending_gnu_name.take())
            .unwrap_or_else(|| parse_ustar_path(&header));
        let raw_link = pending_pax_link
            .take()
            .or_else(|| pending_gnu_link.take())
            .unwrap_or_else(|| parse_cstr(&header[157..257]));

        let (root_name, rel_segments) = validate_app_archive_path(&raw_path)?;
        match &app_root {
            None => app_root = Some(root_name),
            Some(existing) if existing != &root_name => {
                return Err(UpdateError::InvalidInstallOption {
                    reason: format!(
                        "archive must contain a single .app bundle at root (found '{existing}' and '{root_name}')"
                    ),
                });
            }
            Some(_) => {}
        }

        let dest = join_verified_segments(extract_dir, &rel_segments)?;
        match typeflag {
            b'5' => {
                if size != 0 {
                    return Err(UpdateError::InvalidInstallOption {
                        reason: "tar directory entry has non-zero payload".into(),
                    });
                }
                ensure_real_directory_chain(extract_dir, &rel_segments)?;
                apply_unix_mode(&dest, (mode & 0o777) | 0o700)?;
            }
            b'0' | b'\0' => {
                if rel_segments.len() < 2 {
                    return Err(UpdateError::InvalidInstallOption {
                        reason: "archive root must be a .app directory, not a regular file".into(),
                    });
                }
                total_unpacked = total_unpacked.saturating_add(size);
                if total_unpacked > max_unpacked_bytes {
                    return Err(UpdateError::PayloadTooLarge {
                        limit: max_unpacked_bytes,
                        actual: total_unpacked,
                    });
                }
                ensure_real_directory_chain(extract_dir, &rel_segments[..rel_segments.len() - 1])?;
                let mut out = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&dest)
                    .map_err(|err| tar_io_err("failed to create extracted file", err))?;
                copy_exact_bytes(&mut reader, &mut out, size)?;
                skip_tar_padding(&mut reader, size)?;
                apply_unix_mode(&dest, mode & 0o777)?;
            }
            b'2' => {
                if size != 0 {
                    return Err(UpdateError::InvalidInstallOption {
                        reason: "tar symlink entry has non-zero payload".into(),
                    });
                }
                if rel_segments.len() < 2 {
                    return Err(UpdateError::InvalidInstallOption {
                        reason: "archive root must not be a symlink".into(),
                    });
                }
                validate_internal_symlink(&rel_segments, &raw_link)?;
                ensure_real_directory_chain(extract_dir, &rel_segments[..rel_segments.len() - 1])?;
                create_internal_symlink(&raw_link, &dest)?;
                symlinks.insert(rel_segments, raw_link);
            }
            other => {
                return Err(UpdateError::InvalidInstallOption {
                    reason: format!("unsupported tar entry type 0x{other:02x}"),
                });
            }
        }
    }

    let Some(root_name) = app_root else {
        return Err(UpdateError::InvalidInstallOption {
            reason: "archive did not contain a .app bundle".into(),
        });
    };
    validate_symlink_chains(&root_name, &symlinks)?;
    let app_path = extract_dir.join(root_name);
    let meta =
        fs::symlink_metadata(&app_path).map_err(|err| UpdateError::InvalidInstallOption {
            reason: format!("extracted .app bundle missing: {err}"),
        })?;
    if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
        return Err(UpdateError::InvalidInstallOption {
            reason: "extracted .app root must be a real directory".into(),
        });
    }
    Ok(app_path)
}

/// Replaces `target` directory with `staged_new` using a sibling backup and atomic renames,
/// rolling back to the original directory if swapping in the new bundle fails.
pub fn swap_directory_atomically(staged_new: &Path, target: &Path) -> Result<(), UpdateError> {
    swap_or_rename_directory_atomically(staged_new, target, target).map(|_| ())
}

/// Replaces `current` with `staged_new`, moving the final bundle to `final_target` when it is
/// a free sibling in the same parent directory (for example migrating `CodeNomad Rune.app` to
/// `CodeNomad.app`). Falls back to replacing `current` in place if `final_target` already exists.
/// Returns the final activated bundle path.
pub fn swap_or_rename_directory_atomically(
    staged_new: &Path,
    current: &Path,
    final_target: &Path,
) -> Result<PathBuf, UpdateError> {
    validate_plain_absolute_path(staged_new, "staged_new")?;
    validate_plain_absolute_path(current, "target")?;
    validate_plain_absolute_path(final_target, "final_target")?;
    let target_meta =
        fs::symlink_metadata(current).map_err(|err| UpdateError::InvalidInstallOption {
            reason: format!("target directory unavailable: {err}"),
        })?;
    if target_meta.file_type().is_symlink() || !target_meta.file_type().is_dir() {
        return Err(UpdateError::InvalidInstallOption {
            reason: "target must be a real directory, not a symlink".into(),
        });
    }
    let Some(parent) = current.parent() else {
        return Err(UpdateError::InvalidInstallOption {
            reason: "target directory must have a parent".into(),
        });
    };
    let activate_at = if final_target != current
        && final_target.parent() == Some(parent)
        && fs::symlink_metadata(final_target).is_err()
    {
        final_target
    } else {
        current
    };
    let sibling_next = unique_sibling_path(parent, ".codenomad-rune-next", ".app");
    let sibling_prev = unique_sibling_path(parent, ".codenomad-rune-prev", ".app");

    // Place the extracted bundle on the same filesystem as `current` so the final swap is atomic.
    if fs::rename(staged_new, &sibling_next).is_err() {
        if let Err(err) = copy_dir_recursive(staged_new, &sibling_next) {
            let _ = fs::remove_dir_all(&sibling_next);
            return Err(err);
        }
    }

    if let Err(err) = fs::rename(current, &sibling_prev) {
        let _ = fs::remove_dir_all(&sibling_next);
        return Err(UpdateError::Io {
            reason: format!("failed to move current bundle aside: {err}"),
        });
    }

    if let Err(err) = fs::rename(&sibling_next, activate_at) {
        let _ = fs::rename(&sibling_prev, current);
        let _ = fs::remove_dir_all(&sibling_next);
        return Err(UpdateError::Io {
            reason: format!("failed to activate updated bundle (rolled back): {err}"),
        });
    }

    let _ = fs::remove_dir_all(&sibling_prev);
    Ok(activate_at.to_path_buf())
}

/// Copies and fsyncs `staged_file` into a unique sibling temp file beside `target_file`
/// with mode `0o755` on Unix, ready for a single atomic rename in [`commit_file_replacement`].
pub(crate) fn stage_file_replacement_sibling(
    staged_file: &Path,
    target_file: &Path,
) -> Result<PathBuf, UpdateError> {
    validate_plain_absolute_path(staged_file, "staged_file")?;
    validate_linux_appimage_target(target_file)?;
    let parent = target_file
        .parent()
        .ok_or_else(|| UpdateError::InvalidInstallOption {
            reason: "target file must have a parent directory".into(),
        })?;
    let temp = unique_sibling_path(parent, ".codenomad-rune-update", ".tmp");
    let copy_result = (|| -> Result<(), UpdateError> {
        let mut src = File::open(staged_file).map_err(|err| UpdateError::Io {
            reason: format!("failed to open staged update file: {err}"),
        })?;
        let mut dst = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
            .map_err(|err| UpdateError::Io {
                reason: format!("failed to create replacement temp file: {err}"),
            })?;
        io::copy(&mut src, &mut dst).map_err(|err| UpdateError::Io {
            reason: format!("failed copying staged update file: {err}"),
        })?;
        dst.flush()
            .and_then(|_| dst.sync_all())
            .map_err(|err| UpdateError::Io {
                reason: format!("failed syncing replacement temp file: {err}"),
            })?;
        drop(dst);
        apply_unix_mode(&temp, 0o755)?;
        Ok(())
    })();
    if let Err(err) = copy_result {
        let _ = fs::remove_file(&temp);
        return Err(err);
    }
    Ok(temp)
}

/// Atomically renames a sibling file produced by [`stage_file_replacement_sibling`] over `target_file`.
pub(crate) fn commit_file_replacement(
    temp_sibling: &Path,
    target_file: &Path,
) -> Result<(), UpdateError> {
    if let Err(err) = fs::rename(temp_sibling, target_file) {
        let _ = fs::remove_file(temp_sibling);
        return Err(UpdateError::Io {
            reason: format!("failed to replace target executable: {err}"),
        });
    }
    Ok(())
}

/// Atomically replaces `target_file` by staging a copy in the same directory, syncing,
/// applying `0o755` on Unix, and renaming over `target_file`.
pub fn replace_file_atomically(staged_file: &Path, target_file: &Path) -> Result<(), UpdateError> {
    let temp = stage_file_replacement_sibling(staged_file, target_file)?;
    commit_file_replacement(&temp, target_file)
}

fn unique_sibling_path(parent: &Path, prefix: &str, suffix: &str) -> PathBuf {
    let seq = SWAP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    parent.join(format!(
        "{prefix}-{}-{seq}-{nanos}{suffix}",
        std::process::id()
    ))
}

fn validate_app_archive_path(raw: &str) -> Result<(String, Vec<String>), UpdateError> {
    if raw.is_empty() || raw.contains('\0') || raw.contains('\\') {
        return Err(UpdateError::InvalidInstallOption {
            reason: format!("invalid archive entry path: {raw:?}"),
        });
    }
    if raw.starts_with('/') {
        return Err(UpdateError::InvalidInstallOption {
            reason: format!("absolute path not allowed in archive: {raw}"),
        });
    }
    let trimmed = raw.strip_prefix("./").unwrap_or(raw).trim_end_matches('/');
    if trimmed.is_empty() {
        return Err(UpdateError::InvalidInstallOption {
            reason: "archive contains empty root entry".into(),
        });
    }
    let mut segments = Vec::new();
    for part in trimmed.split('/') {
        if part.is_empty()
            || part == "."
            || part == ".."
            || part.contains(':')
            || part.chars().any(char::is_control)
        {
            return Err(UpdateError::InvalidInstallOption {
                reason: format!("unsafe archive path component in '{raw}'"),
            });
        }
        segments.push(part.to_string());
    }
    let root = &segments[0];
    if root.len() <= 4 || !root.ends_with(".app") {
        return Err(UpdateError::InvalidInstallOption {
            reason: format!("archive top-level entry must be a .app bundle, got '{root}'"),
        });
    }
    Ok((root.clone(), segments))
}

fn validate_internal_symlink(rel_segments: &[String], target: &str) -> Result<(), UpdateError> {
    if target.is_empty()
        || target.starts_with('/')
        || target.contains('\0')
        || target.contains('\\')
        || target.contains(':')
    {
        return Err(UpdateError::InvalidInstallOption {
            reason: format!("unsafe symlink target in archive: {target:?}"),
        });
    }
    // Resolve target relative to symlink's parent directory and verify it stays strictly within `<App>.app`.
    let mut stack: Vec<&str> = rel_segments[..rel_segments.len() - 1]
        .iter()
        .map(String::as_str)
        .collect();
    for comp in Path::new(target).components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(part) => {
                let s = part
                    .to_str()
                    .ok_or_else(|| UpdateError::InvalidInstallOption {
                        reason: "non-UTF-8 symlink target".into(),
                    })?;
                stack.push(s);
            }
            Component::ParentDir => {
                if stack.len() <= 1 {
                    return Err(UpdateError::InvalidInstallOption {
                        reason: format!("symlink target escapes .app bundle: {target}"),
                    });
                }
                stack.pop();
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(UpdateError::InvalidInstallOption {
                    reason: format!("absolute symlink target not allowed: {target}"),
                });
            }
        }
    }
    if stack.first().map(|s| *s) != Some(rel_segments[0].as_str()) {
        return Err(UpdateError::InvalidInstallOption {
            reason: format!("symlink target leaves .app root: {target}"),
        });
    }
    Ok(())
}

/// Resolves every symlink chain within the extracted `.app` bundle (up to `MAX_SYMLINK_CHAIN_DEPTH`
/// hops) to ensure chained symlinks cannot bounce out of `<App>.app` or form cycles.
fn validate_symlink_chains(
    root_name: &str,
    symlinks: &HashMap<Vec<String>, String>,
) -> Result<(), UpdateError> {
    for (link_segments, first_target) in symlinks {
        let mut stack: Vec<String> = link_segments[..link_segments.len() - 1].to_vec();
        let mut pending: Vec<String> = first_target
            .split('/')
            .filter(|s| !s.is_empty() && *s != ".")
            .map(str::to_owned)
            .collect();
        pending.reverse();
        let mut hops = 0usize;

        while let Some(part) = pending.pop() {
            if part == ".." {
                if stack.len() <= 1 {
                    return Err(UpdateError::InvalidInstallOption {
                        reason: format!(
                            "chained symlink escapes .app bundle from '{}'",
                            link_segments.join("/")
                        ),
                    });
                }
                stack.pop();
                continue;
            }
            stack.push(part);
            if stack.first().map(String::as_str) != Some(root_name) {
                return Err(UpdateError::InvalidInstallOption {
                    reason: format!(
                        "chained symlink leaves .app root from '{}'",
                        link_segments.join("/")
                    ),
                });
            }
            if let Some(next_target) = symlinks.get(&stack) {
                hops += 1;
                if hops > MAX_SYMLINK_CHAIN_DEPTH {
                    return Err(UpdateError::InvalidInstallOption {
                        reason: format!(
                            "symlink chain exceeds maximum depth from '{}'",
                            link_segments.join("/")
                        ),
                    });
                }
                stack.pop();
                let mut next_parts: Vec<String> = next_target
                    .split('/')
                    .filter(|s| !s.is_empty() && *s != ".")
                    .map(str::to_owned)
                    .collect();
                next_parts.reverse();
                pending.extend(next_parts);
            }
        }
    }
    Ok(())
}

fn join_verified_segments(base: &Path, segments: &[String]) -> Result<PathBuf, UpdateError> {
    let mut path = base.to_path_buf();
    for seg in segments {
        path.push(seg);
    }
    Ok(path)
}

fn ensure_real_directory_chain(base: &Path, segments: &[String]) -> Result<(), UpdateError> {
    let mut cursor = base.to_path_buf();
    for seg in segments {
        cursor.push(seg);
        match fs::symlink_metadata(&cursor) {
            Ok(meta) => {
                if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
                    return Err(UpdateError::InvalidInstallOption {
                        reason: format!(
                            "archive path traverses symlink or non-directory at '{}'",
                            cursor.display()
                        ),
                    });
                }
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                fs::create_dir(&cursor).map_err(|err| UpdateError::Io {
                    reason: format!("failed to create extracted directory: {err}"),
                })?;
            }
            Err(err) => {
                return Err(UpdateError::Io {
                    reason: format!("failed inspecting extracted path: {err}"),
                });
            }
        }
    }
    Ok(())
}

fn read_tar_block(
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

fn verify_tar_checksum(header: &[u8; TAR_BLOCK]) -> Result<(), UpdateError> {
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

fn parse_tar_octal(field: &[u8]) -> Result<u64, UpdateError> {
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

fn parse_cstr(field: &[u8]) -> String {
    let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
    String::from_utf8_lossy(&field[..end]).into_owned()
}

fn parse_ustar_path(header: &[u8; TAR_BLOCK]) -> String {
    let name = parse_cstr(&header[0..100]);
    let prefix = parse_cstr(&header[345..500]);
    if prefix.is_empty() {
        name
    } else {
        format!("{prefix}/{name}")
    }
}

fn trim_nul_utf8(bytes: &[u8]) -> Result<String, UpdateError> {
    let trimmed = bytes.strip_suffix(b"\0").unwrap_or(bytes);
    String::from_utf8(trimmed.to_vec()).map_err(|_| UpdateError::InvalidInstallOption {
        reason: "non-UTF-8 tar extended path".into(),
    })
}

fn parse_pax_records(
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

fn copy_exact_bytes(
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

fn skip_tar_padding(reader: &mut impl io::Read, size: u64) -> Result<(), UpdateError> {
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

fn tar_io_err(msg: &str, err: io::Error) -> UpdateError {
    UpdateError::Io {
        reason: format!("{msg}: {err}"),
    }
}

fn apply_unix_mode(path: &Path, mode: u32) -> Result<(), UpdateError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).map_err(|err| {
            UpdateError::Io {
                reason: format!("failed setting permissions on '{}': {err}", path.display()),
            }
        })?;
    }
    #[cfg(not(unix))]
    {
        let _ = (path, mode);
    }
    Ok(())
}

fn create_internal_symlink(target: &str, link_path: &Path) -> Result<(), UpdateError> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link_path).map_err(|err| UpdateError::Io {
            reason: format!("failed creating symlink '{}': {err}", link_path.display()),
        })?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = (target, link_path);
        Err(UpdateError::UnsupportedPlatform {
            detail: "macOS bundle symlink extraction requires Unix".into(),
        })
    }
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), UpdateError> {
    fs::create_dir(dst).map_err(|err| UpdateError::Io {
        reason: format!("failed creating destination directory: {err}"),
    })?;
    for entry in fs::read_dir(src).map_err(|err| UpdateError::Io {
        reason: format!("failed listing staged bundle: {err}"),
    })? {
        let entry = entry.map_err(|err| UpdateError::Io {
            reason: format!("failed reading staged entry: {err}"),
        })?;
        let file_type = entry.file_type().map_err(|err| UpdateError::Io {
            reason: format!("failed reading entry type: {err}"),
        })?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if file_type.is_dir() {
            copy_dir_recursive(&from, &to)?;
        } else if file_type.is_file() {
            fs::copy(&from, &to).map_err(|err| UpdateError::Io {
                reason: format!("failed copying staged file: {err}"),
            })?;
        } else if file_type.is_symlink() {
            #[cfg(unix)]
            {
                let link_target = fs::read_link(&from).map_err(|err| UpdateError::Io {
                    reason: format!("failed reading staged symlink: {err}"),
                })?;
                std::os::unix::fs::symlink(&link_target, &to).map_err(|err| UpdateError::Io {
                    reason: format!("failed copying staged symlink: {err}"),
                })?;
            }
            #[cfg(not(unix))]
            {
                return Err(UpdateError::UnsupportedPlatform {
                    detail: "symlink copy requires Unix".into(),
                });
            }
        }
    }
    Ok(())
}
