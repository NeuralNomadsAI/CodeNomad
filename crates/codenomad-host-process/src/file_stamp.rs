//! Cross-platform non-symlink file/directory identity stamps matching
//! `packages/tauri-app/src-tauri/src/device_speech_hex_files.rs`.
use std::{
    fs::{self, Metadata},
    io,
    path::Path,
};

#[cfg(unix)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FileStamp(u64, u64, u64, i64, i64, i64, i64);

#[cfg(windows)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FileStamp(u32, u64, u64, i64, i64);

impl FileStamp {
    pub fn len(&self) -> u64 {
        self.2
    }

    pub fn is_empty(&self) -> bool {
        self.2 == 0
    }

    /// Formats the stamp identically to Node.js `hex-files.mjs` (`dev:ino:size:mtimeNs:ctimeNs`).
    pub fn node_stamp(&self) -> String {
        #[cfg(unix)]
        {
            let mtime_ns = i128::from(self.3) * 1_000_000_000 + i128::from(self.4);
            let ctime_ns = i128::from(self.5) * 1_000_000_000 + i128::from(self.6);
            format!("{}:{}:{}:{mtime_ns}:{ctime_ns}", self.0, self.1, self.2)
        }
        #[cfg(windows)]
        {
            const WINDOWS_TO_UNIX_EPOCH_TICKS: i128 = 116_444_736_000_000_000;
            let mtime_ns = (i128::from(self.3) - WINDOWS_TO_UNIX_EPOCH_TICKS) * 100;
            let ctime_ns = (i128::from(self.4) - WINDOWS_TO_UNIX_EPOCH_TICKS) * 100;
            format!("{}:{}:{}:{mtime_ns}:{ctime_ns}", self.0, self.1, self.2)
        }
    }
}

pub fn check_plain_directory(path: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() || !plain(&metadata) {
        return Err(io::Error::from(io::ErrorKind::InvalidData));
    }
    Ok(())
}

#[cfg(unix)]
fn plain(meta: &Metadata) -> bool {
    !meta.is_symlink()
}

#[cfg(windows)]
fn plain(meta: &Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
}

#[cfg(unix)]
pub fn file_stamp(path: &Path) -> io::Result<FileStamp> {
    use std::os::unix::fs::MetadataExt;
    let info = fs::symlink_metadata(path)?;
    if !info.is_file() || !plain(&info) {
        return Err(io::Error::from(io::ErrorKind::InvalidData));
    }
    Ok(FileStamp(
        info.dev(),
        info.ino(),
        info.len(),
        info.mtime(),
        info.mtime_nsec(),
        info.ctime(),
        info.ctime_nsec(),
    ))
}

#[cfg(windows)]
pub fn file_stamp(path: &Path) -> io::Result<FileStamp> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_BASIC_INFO, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_READ_ATTRIBUTES, FileBasicInfo, GetFileInformationByHandle,
        GetFileInformationByHandleEx,
    };
    let file = fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || !plain(&meta) {
        return Err(io::Error::from(io::ErrorKind::InvalidData));
    }
    let mut identity: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    let mut basic: FILE_BASIC_INFO = unsafe { std::mem::zeroed() };
    let handle = file.as_raw_handle();
    // SAFETY: `handle` is an open file handle owned by `file`, and both out structs are POD.
    let success = unsafe {
        GetFileInformationByHandle(handle, &mut identity) != 0
            && GetFileInformationByHandleEx(
                handle,
                FileBasicInfo,
                (&mut basic as *mut FILE_BASIC_INFO).cast(),
                std::mem::size_of_val(&basic) as u32,
            ) != 0
    };
    if !success {
        return Err(io::Error::last_os_error());
    }
    let index = (u64::from(identity.nFileIndexHigh) << 32) | u64::from(identity.nFileIndexLow);
    Ok(FileStamp(
        identity.dwVolumeSerialNumber,
        index,
        meta.len(),
        basic.LastWriteTime,
        basic.ChangeTime,
    ))
}
