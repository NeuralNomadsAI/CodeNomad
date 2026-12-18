//! Windows handle-anchored directory and file operations (`NtCreateFile`, `NtSetInformationFile`,
//! `GetFileInformationByHandleEx`, `SetFileInformationByHandle`, `GetFinalPathNameByHandleW`).

use std::{
    ffi::{OsStr, OsString},
    fs,
    io::{self, ErrorKind, Read, Write},
    path::Path,
};

use cap_std::fs::Dir;

use super::DirIdentity;

fn validate_component(name: &OsStr) -> io::Result<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt;
    if name.is_empty() || name == OsStr::new(".") || name == OsStr::new("..") {
        return Err(io::Error::new(ErrorKind::InvalidInput, "Invalid path component"));
    }
    let wide: Vec<u16> = name.encode_wide().collect();
    if wide.is_empty()
        || wide.len() > (u16::MAX as usize / 2)
        || wide.iter().any(|&u| u == 0 || u == b'\\' as u16 || u == b'/' as u16)
    {
        return Err(io::Error::new(ErrorKind::InvalidInput, "Invalid path component"));
    }
    Ok(wide)
}

fn nt_status_to_io(status: windows_sys::Win32::Foundation::NTSTATUS) -> io::Error {
    use windows_sys::Win32::Foundation::{RtlNtStatusToDosError, STATUS_OBJECT_NAME_COLLISION};
    if status == STATUS_OBJECT_NAME_COLLISION {
        return io::Error::new(ErrorKind::AlreadyExists, "Object already exists");
    }
    // SAFETY: `RtlNtStatusToDosError` accepts any NTSTATUS value.
    let dos = unsafe { RtlNtStatusToDosError(status) };
    io::Error::from_raw_os_error(dos as i32)
}

const OBJ_CASE_INSENSITIVE: u32 = 0x0000_0040;

/// Opens a single direct child directory of `parent` strictly WITHOUT following symlinks or
/// Windows junctions/reparse points, even when the link target lies inside `parent`.
pub(in crate::temporary_workspaces) fn open_dir_nofollow(parent: &Dir, name: &OsStr) -> io::Result<Dir> {
    use cap_std::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, GetFileInformationByHandle,
    };
    let _ = validate_component(name)?;
    let mut opts = cap_std::fs::OpenOptions::new();
    opts.read(true).custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT);
    let file = parent.open_with(name, &opts)?.into_std();
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: `file` owns the handle and `info` is valid writable memory for this call.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if (info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0
        || (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) == 0
    {
        return Err(io::Error::new(ErrorKind::InvalidInput, "Not a physical directory"));
    }
    Ok(Dir::from_std_file(file))
}

/// Creates a single direct child directory of `parent` strictly relative to `parent`'s open OS
/// handle (`NtCreateFile` with `RootDirectory` on Windows, `mkdirat` on Unix), never rebuilding a
/// filesystem path.
pub(in crate::temporary_workspaces) fn create_dir_anchored(parent: &Dir, name: &OsStr) -> io::Result<()> {
    use std::{
        mem::size_of,
        os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
        ptr::{null, null_mut},
    };
    use windows_sys::{
        Wdk::{
            Foundation::OBJECT_ATTRIBUTES,
            Storage::FileSystem::{
                FILE_CREATE, FILE_DIRECTORY_FILE, FILE_OPEN_REPARSE_POINT, FILE_SYNCHRONOUS_IO_NONALERT, NtCreateFile,
            },
        },
        Win32::{
            Foundation::{HANDLE, STATUS_SUCCESS, UNICODE_STRING},
            Storage::FileSystem::{
                FILE_ATTRIBUTE_NORMAL, FILE_LIST_DIRECTORY, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
                SYNCHRONIZE,
            },
            System::IO::IO_STATUS_BLOCK,
        },
    };

    let mut wide = validate_component(name)?;
    let byte_len = (wide.len() * 2) as u16;
    let obj_name = UNICODE_STRING { Length: byte_len, MaximumLength: byte_len, Buffer: wide.as_mut_ptr() };
    let oa = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: parent.as_raw_handle(),
        ObjectName: &obj_name,
        Attributes: OBJ_CASE_INSENSITIVE,
        SecurityDescriptor: null(),
        SecurityQualityOfService: null(),
    };
    let mut handle: HANDLE = null_mut();
    let mut iosb: IO_STATUS_BLOCK = unsafe { std::mem::zeroed() };
    // SAFETY: `parent` owns `RootDirectory`, `obj_name` points into live `wide`, and output buffers are valid.
    let status = unsafe {
        NtCreateFile(
            &mut handle,
            FILE_LIST_DIRECTORY | SYNCHRONIZE,
            &oa,
            &mut iosb,
            null(),
            FILE_ATTRIBUTE_NORMAL,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            FILE_CREATE,
            FILE_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT,
            null(),
            0,
        )
    };
    if status != STATUS_SUCCESS {
        return Err(nt_status_to_io(status));
    }
    if !handle.is_null() {
        // SAFETY: `NtCreateFile` returned a freshly created owned handle.
        let _owned = unsafe { OwnedHandle::from_raw_handle(handle) };
    }
    Ok(())
}

/// Enumerates direct entry names of `dir` strictly through its open OS handle, without
/// reconstructing paths (`GetFileInformationByHandleEx` on Windows, `fdopendir` on Unix).
pub(super) fn list_dir_entries_anchored(dir: &Dir) -> io::Result<Vec<OsString>> {
    use std::os::windows::{ffi::OsStringExt, io::AsRawHandle};
    use windows_sys::Win32::{
        Foundation::ERROR_NO_MORE_FILES,
        Storage::FileSystem::{
            FILE_FULL_DIR_INFO, FileFullDirectoryInfo, FileFullDirectoryRestartInfo, GetFileInformationByHandleEx,
        },
    };

    let handle = dir.as_raw_handle();
    let mut entries = Vec::new();
    // 8-byte aligned buffer for `FILE_FULL_DIR_INFO` records.
    let mut buf = vec![0u64; 2048];
    let buf_bytes = buf.len() * std::mem::size_of::<u64>();
    let mut first = true;
    loop {
        let class = if first { FileFullDirectoryRestartInfo } else { FileFullDirectoryInfo };
        first = false;
        // SAFETY: `handle` is live and `buf` has valid aligned storage of `buf_bytes` bytes.
        let ok = unsafe { GetFileInformationByHandleEx(handle, class, buf.as_mut_ptr().cast(), buf_bytes as u32) };
        if ok == 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) {
                break;
            }
            return Err(err);
        }
        let base = buf.as_ptr().cast::<u8>();
        let mut offset = 0usize;
        loop {
            if offset + std::mem::size_of::<FILE_FULL_DIR_INFO>() > buf_bytes {
                return Err(io::Error::new(ErrorKind::InvalidData, "Truncated directory entry record"));
            }
            // SAFETY: `offset` is bounded within `buf` and aligned by Windows to 8 bytes.
            let info = unsafe { &*(base.add(offset).cast::<FILE_FULL_DIR_INFO>()) };
            let name_bytes = info.FileNameLength as usize;
            let name_start = offset + std::mem::offset_of!(FILE_FULL_DIR_INFO, FileName);
            if !name_bytes.is_multiple_of(2) || name_start + name_bytes > buf_bytes {
                return Err(io::Error::new(ErrorKind::InvalidData, "Invalid directory entry name length"));
            }
            // SAFETY: `name_start..name_start + name_bytes` lies inside `buf` with u16 alignment.
            let units = unsafe { std::slice::from_raw_parts(base.add(name_start).cast::<u16>(), name_bytes / 2) };
            let name = OsString::from_wide(units);
            if name != OsStr::new(".") && name != OsStr::new("..") {
                entries.push(name);
            }
            if info.NextEntryOffset == 0 {
                break;
            }
            offset = offset.saturating_add(info.NextEntryOffset as usize);
        }
    }
    Ok(entries)
}

/// Reads a direct regular file inside `parent` strictly without following symlinks or reparse
/// points. Returns `Ok(None)` when the entry does not exist.
pub(in crate::temporary_workspaces) fn read_file_anchored(parent: &Dir, name: &OsStr) -> io::Result<Option<String>> {
    use cap_std::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_FLAG_OPEN_REPARSE_POINT, GetFileInformationByHandle,
    };
    let _ = validate_component(name)?;
    let mut opts = cap_std::fs::OpenOptions::new();
    opts.read(true).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    let mut file = match parent.open_with(name, &opts) {
        Ok(f) => f.into_std(),
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    };
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: `file` owns the handle and `info` is valid writable memory.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if (info.dwFileAttributes & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DIRECTORY)) != 0 {
        return Err(io::Error::new(ErrorKind::InvalidInput, "Registry file is not a regular file"));
    }
    let mut text = String::new();
    file.read_to_string(&mut text)?;
    Ok(Some(text))
}

/// Atomically writes and replaces `name` inside `parent` strictly relative to `parent`'s open OS
/// handle (no ambient paths, no symlink following).
pub(in crate::temporary_workspaces) fn write_file_atomic_anchored(
    parent: &Dir,
    name: &OsStr,
    body: &[u8],
) -> io::Result<()> {
    use std::{
        mem::{offset_of, size_of},
        os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
        ptr::{null, null_mut},
    };
    use windows_sys::{
        Wdk::{
            Foundation::OBJECT_ATTRIBUTES,
            Storage::FileSystem::{
                FILE_CREATE, FILE_NON_DIRECTORY_FILE, FILE_OPEN_REPARSE_POINT, FILE_RENAME_INFORMATION,
                FILE_RENAME_INFORMATION_0, FILE_SYNCHRONOUS_IO_NONALERT, FileRenameInformation, NtCreateFile,
                NtSetInformationFile,
            },
        },
        Win32::{
            Foundation::{HANDLE, STATUS_SUCCESS, UNICODE_STRING},
            Storage::FileSystem::{
                DELETE, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_WRITE_DATA,
                SYNCHRONIZE,
            },
            System::IO::IO_STATUS_BLOCK,
        },
    };

    let dst_wide = validate_component(name)?;
    let tmp_name = OsString::from(format!("{}.{}.tmp", name.to_string_lossy(), uuid::Uuid::new_v4().simple()));
    let mut tmp_wide = validate_component(&tmp_name)?;
    let tmp_bytes = (tmp_wide.len() * 2) as u16;
    let obj_name = UNICODE_STRING { Length: tmp_bytes, MaximumLength: tmp_bytes, Buffer: tmp_wide.as_mut_ptr() };
    let oa = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: parent.as_raw_handle(),
        ObjectName: &obj_name,
        Attributes: OBJ_CASE_INSENSITIVE,
        SecurityDescriptor: null(),
        SecurityQualityOfService: null(),
    };
    let mut handle: HANDLE = null_mut();
    let mut iosb: IO_STATUS_BLOCK = unsafe { std::mem::zeroed() };
    // SAFETY: `parent` owns `RootDirectory`, `obj_name` points into live `tmp_wide`, and output buffers are valid.
    let status = unsafe {
        NtCreateFile(
            &mut handle,
            DELETE | FILE_WRITE_DATA | SYNCHRONIZE,
            &oa,
            &mut iosb,
            null(),
            FILE_ATTRIBUTE_NORMAL,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            FILE_CREATE,
            FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT,
            null(),
            0,
        )
    };
    if status != STATUS_SUCCESS {
        return Err(nt_status_to_io(status));
    }
    // SAFETY: `NtCreateFile` returned a freshly created owned handle.
    let mut file = fs::File::from(unsafe { OwnedHandle::from_raw_handle(handle) });
    if let Err(err) = file.write_all(body).and_then(|()| file.flush()) {
        drop(file);
        let _ = delete_entry_anchored(parent, &tmp_name, false, None, None);
        return Err(err);
    }

    let name_bytes = dst_wide.len() * 2;
    let total_bytes =
        (offset_of!(FILE_RENAME_INFORMATION, FileName) + name_bytes).max(size_of::<FILE_RENAME_INFORMATION>());
    let words = total_bytes.div_ceil(size_of::<u64>());
    let mut buf = vec![0u64; words];
    let info_ptr = buf.as_mut_ptr().cast::<FILE_RENAME_INFORMATION>();
    // SAFETY: `buf` is 8-byte aligned and at least `total_bytes` long, covering header + `dst_wide`.
    unsafe {
        (*info_ptr).Anonymous = FILE_RENAME_INFORMATION_0 { ReplaceIfExists: true };
        (*info_ptr).RootDirectory = parent.as_raw_handle();
        (*info_ptr).FileNameLength = name_bytes as u32;
        let dst_ptr = buf.as_mut_ptr().cast::<u8>().add(offset_of!(FILE_RENAME_INFORMATION, FileName)).cast::<u16>();
        std::ptr::copy_nonoverlapping(dst_wide.as_ptr(), dst_ptr, dst_wide.len());
    }
    let mut rename_iosb: IO_STATUS_BLOCK = unsafe { std::mem::zeroed() };
    // SAFETY: `file` owns its handle and `buf` holds a valid `FILE_RENAME_INFORMATION` payload of `total_bytes`.
    let rename_status = unsafe {
        NtSetInformationFile(
            file.as_raw_handle(),
            &mut rename_iosb,
            buf.as_ptr().cast(),
            total_bytes as u32,
            FileRenameInformation,
        )
    };
    drop(file);
    if rename_status != STATUS_SUCCESS {
        let _ = delete_entry_anchored(parent, &tmp_name, false, None, None);
        return Err(nt_status_to_io(rename_status));
    }
    Ok(())
}

fn verify_raw_handle_path(
    handle: windows_sys::Win32::Foundation::HANDLE,
    expected_path: &Path,
    scope: &Path,
) -> Result<(), String> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::Storage::FileSystem::{FILE_NAME_NORMALIZED, GetFinalPathNameByHandleW};
    let mut buf = vec![0u16; 260];
    let len = loop {
        // SAFETY: `handle` is live and `buf` has capacity `buf.len()`.
        let n = unsafe { GetFinalPathNameByHandleW(handle, buf.as_mut_ptr(), buf.len() as u32, FILE_NAME_NORMALIZED) };
        if n == 0 {
            return Err(format!("Failed to verify temporary root handle path: {}", io::Error::last_os_error()));
        }
        if (n as usize) < buf.len() {
            break n as usize;
        }
        buf.resize(n as usize + 1, 0);
    };
    let final_os = OsString::from_wide(&buf[..len]);
    let resolved = dunce::simplified(Path::new(&final_os));
    if resolved != expected_path || (!scope.as_os_str().is_empty() && !resolved.starts_with(scope)) {
        return Err("Temporary workspaces root handle resolved outside expected directory".into());
    }
    Ok(())
}

pub(in crate::temporary_workspaces) fn verify_open_root_handle(
    dir: &Dir,
    canonical_root: &Path,
    scope: &Path,
) -> Result<(), String> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, GetFileInformationByHandle,
    };
    let handle = dir.as_raw_handle();
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: `dir` owns `handle` and `info` is valid writable memory for this call.
    if unsafe { GetFileInformationByHandle(handle, &mut info) } == 0 {
        return Err(format!("Failed to inspect temporary root handle: {}", io::Error::last_os_error()));
    }
    if (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) == 0
        || (info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    {
        return Err("Temporary workspaces root handle is not a physical directory".into());
    }
    verify_raw_handle_path(handle, canonical_root, scope)
}

/// Deletes a single direct entry of `parent` strictly by handle/fd without following links.
/// When `require_physical_dir` is true, refuses symlinks/reparse points and non-directories,
/// and returns `ERROR_DIR_NOT_EMPTY` / `DirectoryNotEmpty` atomically if the directory is non-empty.
/// On Windows, `expected_identity` and `expected_path` are verified directly on the opened `DELETE`
/// handle before setting `FileDispositionInfo`, eliminating any close-then-reopen swap window.
pub(in crate::temporary_workspaces) fn delete_entry_anchored(
    parent: &Dir,
    name: &OsStr,
    require_physical_dir: bool,
    expected_identity: Option<DirIdentity>,
    expected_path: Option<(&Path, &Path)>,
) -> io::Result<()> {
    use cap_std::fs::OpenOptionsExt;
    use std::{mem::size_of, os::windows::io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_READONLY,
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_BASIC_INFO, FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_WRITE_ATTRIBUTES, FileBasicInfo, FileDispositionInfo,
        GetFileInformationByHandle, SetFileInformationByHandle,
    };

    let _ = validate_component(name)?;
    let open = |access: u32| {
        let mut opts = cap_std::fs::OpenOptions::new();
        opts.access_mode(access).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS);
        parent.open_with(name, &opts).map(cap_std::fs::File::into_std)
    };
    let (file, can_write_attrs) = match open(DELETE | FILE_WRITE_ATTRIBUTES) {
        Ok(f) => (f, true),
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(()),
        Err(_) => match open(DELETE) {
            Ok(f) => (f, false),
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(()),
            Err(err) => return Err(err),
        },
    };
    let handle = file.as_raw_handle();
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: `file` owns `handle` and `info` is valid writable memory for this call.
    if unsafe { GetFileInformationByHandle(handle, &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if require_physical_dir
        && ((info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) == 0
            || (info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0)
    {
        return Err(io::Error::new(ErrorKind::InvalidInput, "Temporary workspace folder identity changed"));
    }
    if let Some(expected_id) = expected_identity {
        let ino = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
        let actual_id = DirIdentity { dev: u64::from(info.dwVolumeSerialNumber), ino };
        if actual_id != expected_id {
            return Err(io::Error::new(ErrorKind::InvalidInput, "Temporary workspace folder identity changed"));
        }
    }
    if let Some((expected_entry, scope)) = expected_path {
        verify_raw_handle_path(handle, expected_entry, scope)
            .map_err(|m| io::Error::new(ErrorKind::InvalidInput, m))?;
    }
    if can_write_attrs && (info.dwFileAttributes & FILE_ATTRIBUTE_READONLY) != 0 {
        let cleared = info.dwFileAttributes & !FILE_ATTRIBUTE_READONLY;
        let basic = FILE_BASIC_INFO {
            CreationTime: 0,
            LastAccessTime: 0,
            LastWriteTime: 0,
            ChangeTime: 0,
            FileAttributes: if cleared == 0 { FILE_ATTRIBUTE_NORMAL } else { cleared },
        };
        // SAFETY: `handle` is live and `basic` matches `FileBasicInfo` layout.
        let _ = unsafe {
            SetFileInformationByHandle(
                handle,
                FileBasicInfo,
                (&raw const basic).cast(),
                size_of::<FILE_BASIC_INFO>() as u32,
            )
        };
    }
    let disp = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: `handle` is live and `disp` matches `FileDispositionInfo` layout.
    if unsafe {
        SetFileInformationByHandle(
            handle,
            FileDispositionInfo,
            (&raw const disp).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    drop(file);
    Ok(())
}

pub(in crate::temporary_workspaces) fn dir_identity(dir: &Dir) -> io::Result<DirIdentity> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle};
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: `dir` owns the handle and `info` is valid writable memory.
    if unsafe { GetFileInformationByHandle(dir.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let ino = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    Ok(DirIdentity { dev: u64::from(info.dwVolumeSerialNumber), ino })
}
