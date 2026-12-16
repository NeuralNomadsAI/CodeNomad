use std::{
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex, Weak},
};

use axum::http::StatusCode as Status;
use hmac::{Hmac, Mac};
use serde_json::{Value, json};
use sha2::Sha256;
use subtle::ConstantTimeEq;

use super::super::snapshot::{ControlLocation, ResolvedTarget};
use crate::{
    Workspace,
    opencode::Endpoint,
    opencode_settings::fail,
    subagent_depth::{Fail, document::Document, jsonc},
    worktrees::ownership,
};

static REVISION_KEY: LazyLock<[u8; 32]> = LazyLock::new(|| {
    let mut key = [0u8; 32];
    getrandom::fill(&mut key).expect("OS randomness for plugin control revisions");
    key
});

type ConnectionRegistry = Vec<(Weak<Endpoint>, String)>;

static CONNECTION_IDS: LazyLock<Mutex<ConnectionRegistry>> = LazyLock::new(|| Mutex::new(Vec::new()));

fn connection_identity(endpoint: &Arc<Endpoint>) -> String {
    let mut guard = CONNECTION_IDS.lock().unwrap();
    guard.retain(|(weak, _)| weak.strong_count() > 0);
    for (weak, id) in guard.iter() {
        if let Some(existing) = weak.upgrade()
            && Arc::ptr_eq(&existing, endpoint)
        {
            return id.clone();
        }
    }
    let mut nonce = [0u8; 16];
    getrandom::fill(&mut nonce).expect("OS randomness for connection identity");
    let mut hex = String::with_capacity(32);
    for byte in nonce {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    guard.push((Arc::downgrade(endpoint), hex.clone()));
    hex
}

pub(super) fn document_revision(
    workspace_id: &str,
    location: &ControlLocation,
    target: &ResolvedTarget,
    endpoint: &Arc<Endpoint>,
    doc: &Document,
) -> String {
    let conn = connection_identity(endpoint);
    let payload = json!([
        workspace_id,
        location,
        target.scope.as_str(),
        target.path,
        doc.requested,
        doc.write,
        Value::Null,
        conn,
        doc.exists,
        doc.mode,
        doc.bom,
        jsonc::string(&doc.text),
    ]);
    let mut mac = Hmac::<Sha256>::new_from_slice(&*REVISION_KEY).expect("HMAC-SHA256 accepts 32-byte key");
    mac.update(payload.to_string().as_bytes());
    let digest = mac.finalize().into_bytes();
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

pub(super) fn revision_eq(expected: &str, actual: &str) -> bool {
    expected.len() == actual.len() && bool::from(expected.as_bytes().ct_eq(actual.as_bytes()))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PinnedTarget {
    /// Existing target directory: exact canonical path and OS directory identity.
    Existing { canonical: PathBuf, identity: String },
    /// Missing target directory: nearest existing ancestor's exact canonical path and OS identity.
    Missing { ancestor: PathBuf, ancestor_identity: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LocationPin {
    pub(crate) root_canonical: PathBuf,
    pub(crate) root_identity: String,
    pub(crate) target: PinnedTarget,
}

#[derive(Clone, Debug)]
pub(crate) struct PinnedLocation {
    pub(crate) workspace_root: PathBuf,
    pub(crate) directory: String,
    pub(crate) pin: LocationPin,
}

fn nearest_existing_ancestor(path: &Path) -> Option<PathBuf> {
    let mut cur = path.parent();
    while let Some(ancestor) = cur {
        match crate::fs_util::paths::canonicalize(ancestor) {
            Ok(canon) => return (canon == ancestor).then_some(canon),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => cur = ancestor.parent(),
            Err(_) => return None,
        }
    }
    None
}

pub(crate) async fn capture_location_pin(workspace: &Workspace, directory: &str) -> Option<LocationPin> {
    let root = workspace.path.clone();
    let dir = directory.to_owned();
    tokio::task::spawn_blocking(move || {
        let root_canonical = crate::fs_util::paths::canonicalize(&root).ok()?;
        if root_canonical != root {
            return None;
        }
        let root_identity = crate::fs_util::directory_identity(&root_canonical).ok()?;
        let dir_path = Path::new(&dir);
        let target = match crate::fs_util::paths::canonicalize(dir_path) {
            Ok(canon) => {
                if canon != dir_path {
                    return None;
                }
                let identity = crate::fs_util::directory_identity(&canon).ok()?;
                PinnedTarget::Existing { canonical: canon, identity }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                if ownership::resolve_directory(&dir).as_deref() != Some(dir_path) {
                    return None;
                }
                let ancestor = nearest_existing_ancestor(dir_path)?;
                let ancestor_identity = crate::fs_util::directory_identity(&ancestor).ok()?;
                PinnedTarget::Missing { ancestor, ancestor_identity }
            }
            Err(_) => return None,
        };
        Some(LocationPin { root_canonical, root_identity, target })
    })
    .await
    .ok()
    .flatten()
}

pub(crate) fn pin_still_live_sync(root: &Path, dir: &str, pin: &LocationPin) -> bool {
    if crate::fs_util::paths::canonicalize(root).ok().as_ref() != Some(&pin.root_canonical) {
        return false;
    }
    if crate::fs_util::directory_identity(&pin.root_canonical).ok().as_deref() != Some(pin.root_identity.as_str()) {
        return false;
    }
    let dir_path = Path::new(dir);
    match &pin.target {
        PinnedTarget::Existing { canonical, identity } => {
            crate::fs_util::paths::canonicalize(dir_path).ok().as_ref() == Some(canonical)
                && canonical == dir_path
                && crate::fs_util::directory_identity(canonical).ok().as_deref() == Some(identity.as_str())
        }
        PinnedTarget::Missing { ancestor, ancestor_identity } => {
            ownership::resolve_directory(dir).as_deref() == Some(dir_path)
                && crate::fs_util::paths::canonicalize(ancestor).ok().as_ref() == Some(ancestor)
                && crate::fs_util::directory_identity(ancestor).ok().as_deref() == Some(ancestor_identity.as_str())
        }
    }
}

pub(crate) async fn pin_still_live(workspace: &Workspace, directory: &str, pin: &LocationPin) -> bool {
    let root = workspace.path.clone();
    let dir = directory.to_owned();
    let pin = pin.clone();
    tokio::task::spawn_blocking(move || pin_still_live_sync(&root, &dir, &pin)).await.unwrap_or(false)
}

pub(super) fn check_pinned_location_sync(pinned: Option<&PinnedLocation>) -> Result<(), Fail> {
    let Some(pinned) = pinned else {
        return Ok(());
    };
    if !pin_still_live_sync(&pinned.workspace_root, &pinned.directory, &pinned.pin) {
        return Err(fail(Status::FORBIDDEN, "Location is not owned by this workspace"));
    }
    Ok(())
}
