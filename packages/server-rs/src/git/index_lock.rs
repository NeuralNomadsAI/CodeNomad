//! Serialize CodeNomad's ref and index publications with Git's per-checkout lock.
use super::{bad, conflict, path_text, run, user_command};
use crate::Error;
use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

pub(super) struct IndexLock {
    index: PathBuf,
    pub path: PathBuf,
    published: bool,
}

impl IndexLock {
    async fn create(dir: &Path) -> Result<(Self, fs::File), Error> {
        let args = ["rev-parse", "--path-format=absolute", "--git-path", "index"];
        let output = path_text(run(dir, &args, 32768).await?.ok()?.bytes)?;
        let index = PathBuf::from(output.trim_end_matches(['\r', '\n']));
        if !index.is_absolute() || index.file_name().is_none_or(|name| name != "index") {
            return Err(bad("Git read failed"));
        }
        let path = index.with_file_name("index.lock");
        let file = fs::File::create_new(&path).map_err(|_| conflict("Cannot lock Git index"))?;
        Ok((Self { index, path, published: false }, file))
    }

    pub async fn snapshot(dir: &Path) -> Result<Self, Error> {
        let (lock, mut dest) = Self::create(dir).await?;
        let failed = || conflict("Cannot copy Git index");
        let (lock, copied) = tokio::task::spawn_blocking(move || {
            let meta = match fs::symlink_metadata(&lock.index) {
                Ok(meta) if meta.is_file() => meta,
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok((lock, false)),
                _ => return Err(failed()),
            };
            let source = fs::File::open(&lock.index).map_err(|_| failed())?;
            if io::copy(&mut source.take(meta.len()), &mut dest).map_err(|_| failed())? != meta.len() {
                return Err(failed());
            }
            // Git compares the index timestamp to cached worktree stat data.
            dest.set_modified(meta.modified().map_err(|_| failed())?).map_err(|_| failed())?;
            Ok((lock, true))
        })
        .await
        .map_err(|_| failed())??;
        if !copied {
            // A --no-checkout clone has HEAD but no index.
            let mut cmd = user_command::literal_command(dir, &["read-tree", "--empty"]);
            cmd.env("GIT_INDEX_FILE", &lock.path);
            user_command::execute(cmd).await?.mutation()?;
        }
        Ok(lock)
    }

    pub fn publish(mut self) -> Result<(), Error> {
        fs::rename(&self.path, &self.index).map_err(|_| conflict("Cannot update Git index"))?;
        self.published = true;
        Ok(())
    }
}

impl Drop for IndexLock {
    fn drop(&mut self) {
        if !self.published {
            let _ = fs::remove_file(&self.path);
        }
    }
}
