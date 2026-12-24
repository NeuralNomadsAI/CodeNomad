//! The agents and skills of the enabled extensions, written as OpenCode's own files in the global configuration of the
//! connected OpenCode. A ledger beside that configuration, shared by the CodeNomad servers using it, holds what each
//! server wants and the fingerprints of what was written: a file with another content is the user's.
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use crate::{
    Shared,
    fs_util::{node_path::Style, paths::simplify, replace::write_replacing},
    opencode_folder,
};

mod canonical;
#[cfg(test)]
mod tests;

use canonical::{Kind, canonical, kind};

/// The extensions' agents and skills, or the OpenCode connection, changed.
pub(crate) static CHANGED: Notify = Notify::const_new();

const LEDGER: &str = "extension-files.json";
const LEDGER_LOCK: &str = "extension-files.lock";
const RETRY: Duration = Duration::from_secs(30);
/// Entries `user_definitions` reads at most: beyond, everything is taken to be the user's.
const WALK: usize = 10_000;

pub(crate) async fn follow(app: Shared, stop: CancellationToken) {
    retrying(&CHANGED, RETRY, &stop, || publish(&app)).await;
}

/// Publishes at each change, and again after `delay` while it fails.
async fn retrying<F: Future<Output = Result<(), String>>>(
    changed: &Notify,
    delay: Duration,
    stop: &CancellationToken,
    mut publish: impl FnMut() -> F,
) {
    let (mut failed, mut last) = (false, String::new());
    loop {
        tokio::select! {
            _ = stop.cancelled() => return,
            _ = changed.notified() => {}
            _ = tokio::time::sleep(delay), if failed => {}
        }
        let done = publish().await;
        failed = done.is_err();
        let reason = done.err().unwrap_or_default();
        if reason != last && failed {
            eprintln!("extension-files: {reason}");
        }
        last = reason;
    }
}

async fn publish(app: &Shared) -> Result<(), String> {
    let Some(endpoint) = app.native.endpoint() else { return Ok(()) };
    let config = opencode_folder::of(app, &endpoint).await?;
    let data = opencode_folder::namespace(&config)?;
    // OpenCode is reached on loopback: a folder missing here belongs to another machine, behind a forwarded port.
    if !config.is_dir() {
        // Not tried again: only another connection changes it.
        eprintln!("extension-files: nothing written, {} is not on this machine", config.display());
        return Ok(());
    }
    let entries = crate::opencode_wire::config_entries(app.native.client_for(&endpoint), &endpoint)
        .await
        .map_err(|error| format!("OpenCode configuration unavailable ({})", error.detail()))?;
    // The global documents rank below the global folder: what they declare, a file there would override.
    let documents: Vec<Value> = entries
        .into_iter()
        .filter(|entry| {
            let folder = entry["path"].as_str().and_then(|path| Path::new(path).parent());
            folder.is_some_and(|folder| same(folder, &config))
        })
        .collect();
    let app = app.clone();
    tokio::task::spawn_blocking(move || {
        // An unreadable store says nothing about the extensions.
        let Some((store, files)) = super::scripts::agent_files(&app) else {
            return Err("the extension store cannot be read".to_owned());
        };
        let want = files
            .iter()
            .filter_map(|(path, source)| Some((path.clone(), canonical(path, source.as_str()?)?)))
            .collect();
        let home = crate::settings::document::home();
        let users = user_definitions(&config, &home, &documents);
        let kept = reconcile(&config, &data, &store, want, users, |_| {}).map_err(|error| error.to_string())?;
        for path in kept {
            println!("extension-files: {path} is left to the user's own definition");
        }
        Ok(())
    })
    .await
    .map_err(|error| error.to_string())?
}

/// The same path, however it is spelled: Windows case, separators and `\\?\`.
fn same(a: &Path, b: &Path) -> bool {
    Style::host().same(&simplify(a).to_string_lossy(), &simplify(b).to_string_lossy())
}

/// Whether the user defines the agent or skill of a path where OpenCode would rank this server's file above it,
/// found as OpenCode finds them. A project's definitions rank above the global folder by themselves.
fn user_definitions(config: &Path, home: &Path, documents: &[Value]) -> impl Fn(&str) -> bool {
    let (mut agents, mut skills, mut left) = (HashSet::new(), HashSet::new(), WALK);
    let name = |path: &Path| path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    // `{agent,agents}/**/*.md` and `{mode,modes}/*.md`: the header's name, else the path under the folder.
    for (folder, depth) in [("agent", 6), ("agents", 6), ("mode", 0), ("modes", 0)] {
        let base = config.join(folder);
        walk(&base, depth, &mut left, |_, level, files| {
            for file in files.iter().filter(|file| file.extension().is_some_and(|extension| extension == "md")) {
                let stem = file.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                // Where this server writes: the fingerprint says whose that file is.
                if folder != "agents" || level > 0 {
                    // A nested file is named after its path, which is never one of ours.
                    agents.extend(header_name(file).or_else(|| (level == 0).then_some(stem)));
                } else if let Some(other) = header_name(file).filter(|other| *other != stem) {
                    agents.insert(other);
                }
            }
            true
        });
    }
    let own = config.join("skills");
    let roots = [config.join("skill"), own.clone(), home.join(".claude/skills"), home.join(".agents/skills")];
    for base in &roots {
        walk(base, 6, &mut left, |folder, level, files| {
            if files.iter().any(|file| name(file) == "SKILL.md") {
                if folder.parent() != Some(&own) {
                    skills.insert(name(folder));
                }
                return false;
            }
            if level == 0 {
                skills.extend(files.iter().filter_map(|file| name(file).strip_suffix(".md").map(str::to_owned)));
            }
            true
        });
    }
    move |path| match kind(path) {
        _ if left == 0 => true,
        Some(Kind::Agent(id)) => {
            agents.contains(id)
                || documents.iter().any(|document| {
                    let agent = &document["info"]["agents"][id];
                    ["disabled", "system", "description", "mode"].iter().any(|field| !agent[field].is_null())
                })
        }
        Some(Kind::Skill(id)) => skills.contains(id),
        None => true,
    }
}

/// Gives `found` each folder down to `depth` with its level and files, links followed and dependency or hidden folders
/// aside; `false` leaves its folders alone.
fn walk(root: &Path, depth: usize, left: &mut usize, mut found: impl FnMut(&Path, usize, &[PathBuf]) -> bool) {
    let mut queue = vec![(root.to_owned(), 0)];
    while let Some((folder, level)) = queue.pop() {
        let Ok(entries) = fs::read_dir(&folder) else { continue };
        let (mut files, mut folders) = (Vec::new(), Vec::new());
        for entry in entries.flatten() {
            let Some(rest) = left.checked_sub(1) else { return };
            *left = rest;
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if path.is_file() {
                files.push(path);
            } else if path.is_dir()
                && !name.starts_with('.')
                && !["node_modules", "venv", "__pycache__"].contains(&name.as_str())
            {
                folders.push(path);
            }
        }
        if found(&folder, level, &files) && level < depth {
            queue.extend(folders.into_iter().map(|folder| (folder, level + 1)));
        }
    }
}

/// The `name` of a markdown header, which OpenCode takes as the agent's id.
fn header_name(file: &Path) -> Option<String> {
    let text = fs::read_to_string(file).ok()?;
    let header = text.trim_start_matches('\u{feff}').strip_prefix("---")?.split("\n---").next()?;
    let value = header.lines().find_map(|line| line.strip_prefix("name:"))?.trim();
    Some(value.trim_matches(['"', '\'']).to_owned())
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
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
            let Ok(text) = String::from_utf8(fs::read(file)?) else { return Ok(Found::Theirs) };
            // Line endings changed by git leave the file ours.
            let hash = sha256_hex(text.replace("\r\n", "\n").as_bytes());
            Ok(if written.is_some_and(|known| known.contains(&hash)) { Found::Ours(hash) } else { Found::Theirs })
        }
    }
}

/// Brings the files under `config` to what the servers of the ledger want, `want` being this one's, and returns the
/// wanted paths left to the user. Every file is replaced whole, after its fingerprint is recorded, and only if it is
/// still as found: `replacing` is called before that last look.
fn reconcile(
    config: &Path,
    data: &Path,
    store: &Path,
    want: BTreeMap<String, String>,
    users: impl Fn(&str) -> bool,
    mut replacing: impl FnMut(&str),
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
    let this = |owner: &Owner| same(Path::new(&owner.store), Path::new(&store));
    ledger.owners.retain(|owner| this(owner) || !matches!(Path::new(&owner.store).try_exists(), Ok(false)));
    let previous = ledger.owners.iter().position(this);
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
                let hash = sha256_hex(content.as_bytes());
                let mut known = vec![hash.clone()];
                if found != Found::Ours(hash) {
                    if let Found::Ours(current) = &found {
                        known.push(current.clone());
                    }
                    changes.push((path.clone(), found, Some(content)));
                }
                ledger.written.insert(path, known);
            }
            None if matches!(found, Found::Ours(_)) => changes.push((path, found, None)),
            _ => {
                ledger.written.remove(&path);
                if wanted.contains_key(&path) {
                    kept.push(path);
                }
            }
        }
    }
    let write = |path: &Path, bytes: &[u8]| write_replacing(&crate::bench::checked_fixture_path(path)?, bytes);
    let save = |ledger: &Ledger| write(&file, &serde_json::to_vec(ledger)?);
    // Before any file changes: after a crash, the old and the new content are both known as ours.
    save(&ledger)?;
    for (path, seen, content) in changes {
        let target = config.join(&path);
        replacing(&path);
        // The user changed it meanwhile.
        if found(&target, ledger.written.get(&path))? != seen {
            continue;
        }
        let folder = target.parent().expect("a file has a folder");
        match content {
            Some(content) => {
                fs::create_dir_all(folder)?;
                write(&target, content.as_bytes())?;
                ledger.written.insert(path, vec![sha256_hex(content.as_bytes())]);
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
