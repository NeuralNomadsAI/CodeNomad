//! The agents and skills of the enabled extensions, written as OpenCode's own files in the global configuration of the
//! connected OpenCode. A ledger beside that configuration, shared by the CodeNomad servers using it, holds what each
//! server wants and the fingerprints of what was written: a file with another content is the user's.
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::Path,
};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::{
    Shared,
    bundled_plugins::{artifact, lifecycle::AGENTS_CHANGED, provision},
};

mod canonical;
#[cfg(test)]
mod tests;

use canonical::{Kind, canonical, kind};

const LEDGER: &str = "extension-files.json";
const LEDGER_LOCK: &str = "extension-files.lock";

pub(crate) async fn follow(app: Shared, stop: CancellationToken) {
    loop {
        tokio::select! {
            _ = stop.cancelled() => return,
            _ = AGENTS_CHANGED.notified() => {}
        }
        if let Err(reason) = publish(&app).await {
            eprintln!("extension-files: {reason}");
        }
    }
}

async fn publish(app: &Shared) -> Result<(), String> {
    let Some(endpoint) = app.native.endpoint() else { return Ok(()) };
    let paths = provision::discovery_at(app, &endpoint).await?;
    // OpenCode is reached on loopback: a folder missing here belongs to another machine, behind a forwarded port.
    if !paths.config.is_dir() {
        return Err(format!("nothing written, {} is not on this machine", paths.config.display()));
    }
    let entries = crate::opencode_wire::config_entries(app.native.client_for(&endpoint), &endpoint)
        .await
        .map_err(|error| format!("OpenCode configuration unavailable ({})", error.detail()))?;
    // The global documents rank below the global folder: what they declare, a file there would override.
    let documents: Vec<Value> = entries
        .into_iter()
        .filter(|entry| entry["path"].as_str().is_some_and(|path| Path::new(path).parent() == Some(&paths.config)))
        .collect();
    let app = app.clone();
    tokio::task::spawn_blocking(move || {
        // An unreadable store says nothing about the extensions.
        let Some((store, files)) = super::scripts::agent_files(&app) else { return Ok(()) };
        let want = files
            .iter()
            .filter_map(|(path, source)| Some((path.clone(), canonical(path, source.as_str()?)?)))
            .collect();
        let home = crate::settings::document::home();
        let kept = reconcile(&paths.config, &paths.data, &store, want, |path| {
            user_has(&paths.config, &home, &documents, path)
        })
        .map_err(|error| error.to_string())?;
        for path in kept {
            println!("extension-files: {path} is left to the user's own definition");
        }
        Ok(())
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Whether the user defines the agent or skill of `path` where OpenCode would rank this server's file above it.
/// A project's definitions rank above the global folder by themselves.
fn user_has(config: &Path, home: &Path, documents: &[Value], path: &str) -> bool {
    match kind(path) {
        Some(Kind::Agent(id)) => {
            ["agent", "mode", "modes"].iter().any(|folder| config.join(folder).join(format!("{id}.md")).exists())
                || documents.iter().any(|document| {
                    let agent = &document["info"]["agents"][id];
                    ["disabled", "system", "description", "mode"].iter().any(|field| !agent[field].is_null())
                })
        }
        Some(Kind::Skill(id)) => [
            config.join(format!("skill/{id}/SKILL.md")),
            config.join(format!("skill/{id}.md")),
            config.join(format!("skills/{id}.md")),
            home.join(format!(".claude/skills/{id}/SKILL.md")),
            home.join(format!(".agents/skills/{id}/SKILL.md")),
        ]
        .iter()
        .any(|file| file.exists()),
        None => true,
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Ledger {
    /// Oldest change first: the last one wins a path that several provide.
    owners: Vec<Owner>,
    /// The fingerprints of what may be on disk, by path.
    written: BTreeMap<String, Vec<String>>,
}

#[derive(Serialize, Deserialize)]
struct Owner {
    /// The server's extension store: it is what a restart or another version of the server has in common.
    store: String,
    files: BTreeMap<String, String>,
}

#[derive(PartialEq)]
enum Found {
    Nothing,
    /// A content this server or another one wrote.
    Ours(String),
    Theirs,
}

fn found(file: &Path, written: Option<&Vec<String>>) -> io::Result<Found> {
    match fs::symlink_metadata(file) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Found::Nothing),
        // The user keeps a file where a folder would go.
        Err(error) if error.kind() == io::ErrorKind::NotADirectory => Ok(Found::Theirs),
        Err(error) => Err(error),
        Ok(meta) if !meta.is_file() => Ok(Found::Theirs),
        Ok(_) => {
            let hash = artifact::sha256_hex(&fs::read(file)?);
            Ok(if written.is_some_and(|known| known.contains(&hash)) { Found::Ours(hash) } else { Found::Theirs })
        }
    }
}

/// Brings the files under `config` to what the servers of the ledger want, `want` being this one's, and returns the
/// wanted paths left to the user. Every file is replaced whole, after its fingerprint is recorded.
fn reconcile(
    config: &Path,
    data: &Path,
    store: &Path,
    want: BTreeMap<String, String>,
    users: impl Fn(&str) -> bool,
) -> io::Result<Vec<String>> {
    fs::create_dir_all(data)?;
    let lock = fs::OpenOptions::new().write(true).create(true).truncate(false).open(data.join(LEDGER_LOCK))?;
    lock.lock()?;
    let file = data.join(LEDGER);
    // An unreadable ledger stops everything: nothing is changed or deleted on a guess.
    let mut ledger: Ledger = match fs::read(&file) {
        Ok(bytes) => serde_json::from_slice(&bytes)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ledger::default(),
        Err(error) => return Err(error),
    };
    let store = store.to_string_lossy().into_owned();
    // A server whose store is gone wants nothing any more.
    ledger.owners.retain(|owner| owner.store == store || !matches!(Path::new(&owner.store).try_exists(), Ok(false)));
    let previous = ledger.owners.iter().position(|owner| owner.store == store);
    // An unchanged wish keeps its rank: servers that differ do not rewrite each other's files at each start.
    if previous.map(|index| &ledger.owners[index].files) != (!want.is_empty()).then_some(&want) {
        if let Some(index) = previous {
            ledger.owners.remove(index);
        }
        if !want.is_empty() {
            ledger.owners.push(Owner { store, files: want });
        }
    }
    let wanted: BTreeMap<String, String> = ledger.owners.iter().flat_map(|owner| owner.files.clone()).collect();
    let paths: BTreeSet<String> = wanted.keys().chain(ledger.written.keys()).cloned().collect();
    let (mut changes, mut kept) = (Vec::new(), Vec::new());
    for path in paths {
        if kind(&path).is_none() {
            continue;
        }
        let found = found(&config.join(&path), ledger.written.get(&path))?;
        let content = wanted.get(&path).filter(|_| !users(&path));
        match content {
            Some(content) if found != Found::Theirs => {
                let hash = artifact::sha256_hex(content.as_bytes());
                let mut known = vec![hash.clone()];
                if found != Found::Ours(hash) {
                    if let Found::Ours(current) = found {
                        known.push(current);
                    }
                    changes.push((path.clone(), Some(content)));
                }
                ledger.written.insert(path, known);
            }
            None if matches!(found, Found::Ours(_)) => changes.push((path, None)),
            _ => {
                ledger.written.remove(&path);
                if wanted.contains_key(&path) {
                    kept.push(path);
                }
            }
        }
    }
    let save = |ledger: &Ledger| artifact::write_replacing(&file, &serde_json::to_vec(ledger)?);
    // Before any file changes: after a crash, the old and the new content are both known as ours.
    save(&ledger)?;
    for (path, content) in changes {
        let target = config.join(&path);
        let folder = target.parent().expect("a file has a folder");
        match content {
            Some(content) => {
                fs::create_dir_all(folder)?;
                artifact::write_replacing(&target, content.as_bytes())?;
                ledger.written.insert(path, vec![artifact::sha256_hex(content.as_bytes())]);
            }
            None => {
                fs::remove_file(&target)?;
                if matches!(kind(&path), Some(Kind::Skill(_))) {
                    // Only if the user put nothing else in it.
                    let _ = fs::remove_dir(folder);
                }
                ledger.written.remove(&path);
            }
        }
    }
    save(&ledger)?;
    Ok(kept)
}
