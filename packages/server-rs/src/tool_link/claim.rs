//! With another CodeNomad server on the same OpenCode, both link a folder open in both: OpenCode serves the one linked
//! last and does not say which. Each notes here, for the servers of this user, the folders it was just given.
use std::{
    fs,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use crate::{App, bundled_plugins::artifact::sha256_hex, host::log_file};

/// One note per folder, holding the server's process.
fn note(app: &App, directory: &str) -> Option<PathBuf> {
    let folder = dunce::canonicalize(directory).unwrap_or_else(|_| directory.into());
    Some(app.link_claims.get()?.join(sha256_hex(folder.as_os_str().as_encoded_bytes())))
}

fn holder(note: &Path) -> Option<u32> {
    fs::read_to_string(note).ok()?.parse().ok()
}

/// OpenCode has just listed this server's tools for `directory`.
pub(crate) fn take(app: &App, directory: &str) {
    let Some(note) = note(app, directory) else { return };
    let written = note
        .parent()
        .map_or(Ok(()), fs::create_dir_all)
        .and_then(|()| fs::write(&note, std::process::id().to_string()));
    if let Err(err) = written {
        log_file::warn("codenomad", &format!("The link of {directory} could not be noted: {err}"));
    }
}

/// This server no longer links `directory`.
pub(super) fn release(app: &App, directory: &str) {
    if let Some(note) = note(app, directory).filter(|note| holder(note) == Some(std::process::id())) {
        let _ = fs::remove_file(note);
    }
}

/// Whether another running server was given `directory` since this one.
pub(super) fn held_elsewhere(app: &App, directory: &str) -> bool {
    let Some(note) = note(app, directory) else { return false };
    let Some(other) = holder(&note).filter(|pid| *pid != std::process::id()) else { return false };
    let written = fs::metadata(&note).and_then(|metadata| metadata.modified()).ok();
    let since = written.and_then(|time| time.duration_since(UNIX_EPOCH).ok());
    crate::automation::serving(other.into(), since.map_or(u64::MAX, |since| since.as_millis() as u64))
}
