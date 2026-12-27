//! A remote path never goes to the local opener. Publish a complete, uniquely
//! named copy only after all of its reads agreed on the file revision.
use crate::backend::Backend;
use codenomad_client::{files::FileError, history::Result};
use std::path::{Path, PathBuf};
use tokio::io::AsyncWriteExt;

pub(crate) type FileCopy = PathBuf;

pub(crate) async fn fetch_copy(backend: &Backend, directory: &str, path: &str) -> Result<FileCopy> {
    let media = match backend.open_media(directory, path, None).await {
        Ok(Some(file)) => Some(file),
        Ok(None) => return Err(FileError::UnexpectedResponse.into()),
        // A server without range reads can still deliver a normal document.
        Err(error) if error.downcast_ref::<FileError>() == Some(&FileError::NotFound) => None,
        Err(error) => return Err(error),
    };
    let dirs = rune::dirs::AppDirs::new("CodeNomad").ok_or("Missing application folders")?;
    #[cfg(mobile)]
    let folder = rune::dirs::AppDirs::cache(&dirs).join("shared");
    #[cfg(not(mobile))]
    let folder = dirs
        .downloads()
        .ok_or("Missing downloads folder")?
        .join("CodeNomad");
    let name = path.rsplit(['/', '\\']).next().unwrap_or_default();
    let name = name.replace([':', '<', '>', '"', '|', '?', '*'], "_");
    tokio::fs::create_dir_all(&folder).await?;
    let file =
        tokio::task::spawn_blocking(move || tempfile::NamedTempFile::new_in(folder)).await??;
    let (writer, pending) = file.into_parts();
    let mut writer = tokio::fs::File::from_std(writer);
    if let Some(file) = media {
        writer.write_all(&file.first).await?;
        let mut offset = file.first.len() as u64;
        while offset < file.length {
            let block = file.block_at(offset).await?;
            writer.write_all(&block).await?;
            offset += block.len() as u64;
        }
    } else {
        let preview = if codenomad_client::files::host_path(directory, path) {
            backend.preview_host_file(path).await?
        } else {
            backend.preview_file(directory, path).await?
        };
        writer.write_all(&preview.bytes).await?;
    }
    writer.flush().await?;
    drop(writer);
    tokio::task::spawn_blocking(move || publish(pending, &name)).await?
}

fn publish(mut pending: tempfile::TempPath, name: &str) -> Result<PathBuf> {
    let stem = Path::new(name)
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or("Missing filename")?;
    let extension = &name[stem.len()..];
    let mut target = pending.with_file_name(name);
    for n in 1_u64.. {
        match pending.persist_noclobber(&target) {
            Ok(()) => return Ok(target),
            Err(err) if err.error.kind() == std::io::ErrorKind::AlreadyExists => {
                pending = err.path;
                target.set_file_name(format!("{stem} ({n}){extension}"));
            }
            Err(err) => return Err(err.error.into()),
        }
    }
    unreachable!()
}

#[cfg(test)]
#[test]
fn another_external_open_preserves_edits_to_the_first_copy() {
    let root = tempfile::tempdir().unwrap();
    let copy = || {
        tempfile::NamedTempFile::new_in(root.path())
            .unwrap()
            .into_temp_path()
    };
    let original = publish(copy(), "notes.fr.md").unwrap();
    std::fs::write(&original, b"local edits").unwrap();
    let second = publish(copy(), "notes.fr.md").unwrap();
    assert_eq!(second, root.path().join("notes.fr (1).md"));
    assert_eq!(std::fs::read(original).unwrap(), b"local edits");
}
