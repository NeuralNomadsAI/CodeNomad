use super::{Files, Result, fs, plain, sync_directory};
use crate::{
    composer::{
        draft::MAX_FILE,
        draft_storage::{MAX_DEVICE_BYTES, MAX_DEVICE_FILES, SavedParts, valid_digest},
    },
    workspace::{MAX_BYTES, Snapshot, Tab, decode},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::ErrorKind,
    path::PathBuf,
    sync::Arc,
};

const DIR: &str = "composer-draft-blobs";
pub(crate) type Payloads = BTreeMap<String, Arc<[u8]>>;

fn parts(snapshot: &Snapshot) -> impl Iterator<Item = &SavedParts> {
    // Keep the selected tab first if a snapshot reaches the aggregate budget.
    snapshot
        .active
        .into_iter()
        .chain((0..snapshot.tabs.len()).filter(|index| Some(*index) != snapshot.active))
        .filter_map(|index| match snapshot.tabs.get(index)? {
            Tab::Workspace(workspace) => Some(workspace.attachment_parts.values()),
            Tab::Blank | Tab::SideCar(_) => None,
        })
        .flatten()
}

pub(crate) fn payloads(snapshot: &Snapshot) -> Payloads {
    parts(snapshot)
        .flat_map(SavedParts::blobs)
        .filter_map(|blob| Some((blob.digest.clone(), blob.bytes.as_ref()?.clone())))
        .collect()
}

fn parse(bytes: &[u8]) -> Result<Snapshot> {
    decode(bytes).map_err(|_| "invalid saved workspace".into())
}

fn blob_name(digest: &str) -> String {
    format!("{DIR}/{digest}")
}

fn admitted(
    snapshot: &Snapshot,
    mut read: impl FnMut(&str, usize) -> Option<Arc<[u8]>>,
) -> Payloads {
    let mut payloads = Payloads::new();
    let mut seen = BTreeSet::new();
    let mut remaining = MAX_DEVICE_BYTES;
    for blob in parts(snapshot).flat_map(SavedParts::blobs) {
        if payloads.len() == MAX_DEVICE_FILES {
            break;
        }
        if seen.insert(blob.digest.as_str())
            && let Some(bytes) = read(&blob.digest, remaining.min(MAX_FILE))
        {
            remaining -= bytes.len();
            payloads.insert(blob.digest.clone(), bytes);
        }
    }
    payloads
}

impl Files {
    fn blob_dir(&self, create: bool) -> Result<Option<PathBuf>> {
        let directory = self.directory.join(DIR);
        if !create
            && matches!(fs::symlink_metadata(&directory), Err(e) if e.kind() == ErrorKind::NotFound)
        {
            return Ok(None);
        }
        if create {
            #[cfg(unix)]
            let builder = {
                use std::os::unix::fs::DirBuilderExt;
                let mut builder = fs::DirBuilder::new();
                builder.mode(0o700);
                builder
            };
            #[cfg(not(unix))]
            let builder = fs::DirBuilder::new();
            match builder.create(&directory) {
                Ok(()) => sync_directory(&self.directory)?,
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.into()),
            }
        }
        plain(&directory, true)?;
        Ok(Some(directory))
    }

    fn sweep_blobs(&self, keep: impl Fn(&str) -> bool) -> Result<()> {
        let Some(directory) = self.blob_dir(false)? else {
            return Ok(());
        };
        for entry in fs::read_dir(&directory)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if (valid_digest(name) && !keep(name)
                || name.starts_with(".state-") && name.ends_with(".tmp"))
                && !entry.file_type()?.is_dir()
            {
                fs::remove_file(entry.path())?;
            }
        }
        sync_directory(&directory)?;
        Ok(())
    }

    pub(super) fn clear_blobs(&self) -> Result<()> {
        self.sweep_blobs(|_| false)
    }

    pub(super) fn load_snapshot(&self) -> Result<Option<Snapshot>> {
        let Some(bytes) = self.load()? else {
            let _ = self.clear_blobs();
            return Ok(None);
        };
        self.load_snapshot_from_bytes(&bytes).map(Some)
    }

    pub(super) fn load_snapshot_from_bytes(&self, bytes: &[u8]) -> Result<Snapshot> {
        let mut snapshot = parse(bytes)?;
        let payloads = if self.blob_dir(false).is_ok_and(|dir| dir.is_some()) {
            admitted(&snapshot, |digest, limit| {
                let bytes = self.load_file(&blob_name(digest), limit).ok()??;
                (codenomad_client::speech::sha256_bytes_hex(&bytes) == digest)
                    .then(|| Arc::from(bytes))
            })
        } else {
            Payloads::new()
        };
        let _ = self.sweep_blobs(|digest| payloads.contains_key(digest));
        for workspace in snapshot.tabs.iter_mut().filter_map(|tab| match tab {
            Tab::Workspace(workspace) => Some(workspace),
            Tab::Blank | Tab::SideCar(_) => None,
        }) {
            for parts in workspace.attachment_parts.values_mut() {
                parts.set_blob_bytes(|digest| payloads.get(digest).cloned());
            }
        }
        Ok(snapshot)
    }

    pub(in crate::platform::storage) fn save_snapshot_with(
        &self,
        bytes: &[u8],
        payloads: &Payloads,
        still_current: impl Fn() -> bool,
    ) -> Result<bool> {
        if !still_current() {
            return Ok(false);
        }
        if payloads.is_empty() && self.blob_dir(false)?.is_none() {
            return self.save_file_if("state.json", MAX_BYTES, bytes, still_current);
        }
        let next = admitted(&parse(bytes)?, |digest, limit| {
            payloads
                .get(digest)
                .filter(|bytes| bytes.len() <= limit)
                .cloned()
        });
        let previous = self.load()?.as_deref().map(parse).transpose()?;
        let previous: BTreeSet<_> = previous
            .iter()
            .flat_map(parts)
            .flat_map(SavedParts::blobs)
            .map(|blob| blob.digest.as_str())
            .collect();
        self.sweep_blobs(|digest| previous.contains(digest))?;
        let write = (|| -> Result<bool> {
            if self.blob_dir(!next.is_empty())?.is_some() {
                for (digest, payload) in &next {
                    if !still_current() {
                        return Ok(false);
                    }
                    let name = blob_name(digest);
                    if !self
                        .load_file(&name, payload.len())
                        .is_ok_and(|bytes| bytes.as_deref() == Some(payload.as_ref()))
                    {
                        self.save_file(&name, MAX_FILE, payload)?;
                    }
                }
            }
            // The metadata rename commits the snapshot. Until then, keep every blob it can name.
            self.save_file_if("state.json", MAX_BYTES, bytes, &still_current)
        })();
        match write {
            Ok(true) => self
                .sweep_blobs(|digest| next.contains_key(digest))
                .map(|()| true),
            Ok(false) => {
                let _ = self.sweep_blobs(|digest| previous.contains(digest));
                Ok(false)
            }
            Err(error) => {
                // A directory sync can fail after rename. Keep the union if publication is uncertain.
                if self
                    .load()
                    .is_ok_and(|current| current.as_deref() != Some(bytes))
                {
                    let _ = self.sweep_blobs(|digest| previous.contains(digest));
                }
                Err(error)
            }
        }
    }
}
