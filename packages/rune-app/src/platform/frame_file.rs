//! Symlink-safe atomic file persistence shared by main-window and preferences placement stores.
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};

pub(super) const MAX_FRAME_BYTES: usize = 512;

fn linked(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_type().is_symlink() || meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

pub(super) fn read_plain_file(path: &Path) -> Option<Vec<u8>> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || linked(&meta) || meta.len() > MAX_FRAME_BYTES as u64 {
        return None;
    }
    let file = File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_FRAME_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() <= MAX_FRAME_BYTES).then_some(bytes)
}

pub(super) fn write_plain_file(path: &Path, tmp_prefix: &str, bytes: &[u8]) -> std::io::Result<()> {
    if bytes.len() > MAX_FRAME_BYTES || !path.is_absolute() {
        return Err(std::io::Error::other("invalid placement frame path"));
    }
    let parent = path
        .parent()
        .ok_or_else(|| std::io::Error::other("missing placement frame parent"))?;
    fs::create_dir_all(parent)?;
    let parent_meta = fs::symlink_metadata(parent)?;
    if !parent_meta.is_dir() || linked(&parent_meta) {
        return Err(std::io::Error::other("invalid placement frame parent"));
    }
    if let Ok(existing) = fs::symlink_metadata(path)
        && (!existing.is_file() || linked(&existing))
    {
        return Err(std::io::Error::other("invalid placement frame target"));
    }
    let tmp_name = format!(
        ".{tmp_prefix}-{}.tmp",
        codenomad_client::http::client_id().map_err(std::io::Error::other)?
    );
    let tmp = parent.join(tmp_name);
    let mut file = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
    let write_res = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

pub(super) fn profile_key_for_placement() -> String {
    if let Some(raw) = super::setting("CODENOMAD_PROFILE")
        && let Ok(key) = crate::host::profile_name(&raw)
    {
        return key;
    }
    if let Some(raw) = super::setting("CODENOMAD_UPDATE_CHANNEL")
        && !raw.trim().is_empty()
    {
        let mut normalized = String::new();
        for ch in raw.trim().to_ascii_lowercase().chars() {
            if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-') {
                normalized.push(ch);
            } else if !normalized.ends_with('-') {
                normalized.push('-');
            }
        }
        if !normalized.is_empty() {
            return normalized;
        }
    }
    if cfg!(debug_assertions) {
        "dev".to_owned()
    } else {
        "stable".to_owned()
    }
}

pub(super) fn profile_state_file(subdir: &str, filename: &str) -> Option<PathBuf> {
    if let Some(dir) = super::setting("RUNE_STATE_DIR")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
    {
        return Some(dir.join(filename));
    }
    let base = {
        #[cfg(target_os = "windows")]
        {
            super::setting("LOCALAPPDATA").map(PathBuf::from)
        }
        #[cfg(target_os = "macos")]
        {
            super::setting("HOME")
                .map(PathBuf::from)
                .map(|home| home.join("Library").join("Application Support"))
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            super::setting("XDG_STATE_HOME")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .or_else(|| {
                    super::setting("HOME")
                        .map(PathBuf::from)
                        .map(|home| home.join(".local").join("state"))
                })
        }
    }?;
    if !base.is_absolute() {
        return None;
    }
    Some(
        base.join("CodeNomad")
            .join(subdir)
            .join(profile_key_for_placement())
            .join(filename),
    )
}
