//! What the server's systemd units start: the copies cleanup has to keep.
use std::{
    ffi::OsStr,
    fs, io,
    path::{Path, PathBuf},
};

use super::{abs_env_path, canonical_path_variants};

pub const SERVER_UNIT_DESCRIPTION: &str = "Description=CodeNomad: start CodeNomad server at login\n";

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn default_systemd_unit_file(home: Option<&OsStr>, unit_name: &str) -> Option<PathBuf> {
    Some(abs_env_path(home)?.join(".config").join("systemd").join("user").join(unit_name))
}

fn is_systemd_abs_path(raw: &str) -> bool {
    Path::new(raw).is_absolute() || (cfg!(windows) && raw.starts_with('/'))
}

pub fn parse_systemd_exec_start(value: &str) -> Option<PathBuf> {
    let trimmed = value.trim_start();
    let (quoted, rest) = trimmed.strip_prefix('"').map_or((false, trimmed), |r| (true, r));
    let (mut out, mut chars, mut closed) = (String::with_capacity(rest.len()), rest.chars(), !quoted);
    while let Some(ch) = chars.next() {
        match ch {
            '"' if quoted => {
                closed = true;
                break;
            }
            c if !quoted && c.is_whitespace() => break,
            '\\' if quoted => out.push(chars.next()?),
            '%' if chars.next() == Some('%') => out.push('%'),
            '$' if chars.next() == Some('$') => out.push('$'),
            '%' | '$' => return None,
            other => out.push(other),
        }
    }
    (closed && is_systemd_abs_path(&out)).then(|| PathBuf::from(out))
}

fn parse_systemd_condition_path(value: &str) -> Option<PathBuf> {
    let (mut out, mut chars) = (String::with_capacity(value.len()), value.chars());
    while let Some(ch) = chars.next() {
        match ch {
            '%' if chars.next() == Some('%') => out.push('%'),
            '%' => return None,
            other => out.push(other),
        }
    }
    is_systemd_abs_path(&out).then(|| PathBuf::from(out))
}

pub fn parse_owned_unit_exe(text: &str) -> Option<PathBuf> {
    if !text.contains(SERVER_UNIT_DESCRIPTION) {
        return None;
    }
    let (mut exec_path, mut cond_path) = (None, None);
    for line in text.lines() {
        if let Some(val) = line.strip_prefix("ExecStart=") {
            if exec_path.replace(parse_systemd_exec_start(val)?).is_some() {
                return None;
            }
        } else if let Some(val) = line.strip_prefix("ConditionPathExists=")
            && cond_path.replace(parse_systemd_condition_path(val)?).is_some()
        {
            return None;
        }
    }
    let exec = exec_path?;
    cond_path.is_none_or(|c| c == exec).then_some(exec)
}

/// The copies the server units start: `unit_file` is the default configuration folder's, and each other
/// folder has its own beside it. `None` when one of them cannot be read or parsed (abort cleanup); a
/// readable file beside the default one without our description is not one of them.
pub fn read_unit_protected_exes(unit_file: Option<&Path>) -> Option<Vec<PathBuf>> {
    let Some(unit_file) = unit_file else { return Some(Vec::new()) };
    let named = format!("{}-", unit_file.file_stem()?.to_str()?);
    let mut exes = read_unit_exe(unit_file, false)?;
    match fs::read_dir(unit_file.parent()?) {
        Ok(entries) => {
            for entry in entries {
                let entry = entry.ok()?;
                let name = entry.file_name();
                let suffix = name.to_str().and_then(|n| n.strip_prefix(&named)?.strip_suffix(".service"));
                if suffix.is_some_and(is_folder_suffix) {
                    exes.extend(read_unit_exe(&entry.path(), true)?);
                }
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(_) => return None,
    }
    Some(exes)
}

/// A configuration folder's suffix in its entry's names: 16 lowercase hexadecimal digits.
fn is_folder_suffix(suffix: &str) -> bool {
    suffix.len() == 16 && suffix.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn read_unit_exe(unit_file: &Path, skip_foreign: bool) -> Option<Vec<PathBuf>> {
    let meta = match fs::symlink_metadata(unit_file) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Some(Vec::new()),
        Err(_) => return None,
    };
    if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > 64 * 1024 {
        return None;
    }
    let text = fs::read_to_string(unit_file).ok()?;
    if skip_foreign && !text.contains(SERVER_UNIT_DESCRIPTION) {
        return Some(Vec::new());
    }
    parse_owned_unit_exe(&text).map(|exe| canonical_path_variants(&exe))
}
