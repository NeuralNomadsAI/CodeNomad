//! Publishes a file whole: a private copy renamed over its name, never over a link's target.
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

fn temporary(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".{}.tmp", uuid::Uuid::new_v4()));
    PathBuf::from(name)
}

fn refuse_directory(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_dir() => Err(io::Error::other(format!(
            "A folder stands where CodeNomad writes a file, and CodeNomad never removes it: {}",
            path.display()
        ))),
        _ => Ok(()),
    }
}

/// A directory link that Windows cannot rename over is removed with `rmdir`, which never removes a regular file or a
/// link's target.
pub fn write_replacing(path: &Path, bytes: &[u8]) -> io::Result<()> {
    refuse_directory(path)?;
    let temp = temporary(path);
    let result = (|| {
        let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        match fs::rename(&temp, path) {
            Ok(()) => return Ok(()),
            Err(e) if matches!(e.kind(), io::ErrorKind::PermissionDenied | io::ErrorKind::IsADirectory) => {
                refuse_directory(path)?;
                let link = fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink());
                if !link {
                    return Err(e);
                }
            }
            Err(e) => return Err(e),
        }
        match fs::remove_dir(path) {
            Ok(()) => fs::rename(&temp, path),
            // Another writer repaired the name meanwhile.
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound
                        | io::ErrorKind::NotADirectory
                        | io::ErrorKind::DirectoryNotEmpty
                        | io::ErrorKind::AlreadyExists
                ) =>
            {
                Ok(())
            }
            Err(e) => Err(e),
        }
    })();
    let _ = fs::remove_file(&temp);
    result
}
