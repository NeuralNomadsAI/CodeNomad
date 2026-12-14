//! Keep the selection file-scoped across the index, checkout and restore source.
use super::{TWO_MIB, bad, path_text, run};
use crate::Error;
use std::{collections::HashSet, path::Path};

fn outside_selection() -> Error {
    bad("Staging requires individual files")
}

// Git checks file/directory collisions as it consumes each name. Send the
// selected deletions before their replacements in the same update-index call.
pub(super) async fn stage_input(dir: &Path, paths: &[String]) -> Result<(Vec<u8>, bool), Error> {
    let dir = dir.to_owned();
    let paths = paths.to_owned();
    tokio::task::spawn_blocking(move || {
        let parents = selected_parents(&paths);
        let mut removed = Vec::new();
        let mut present = Vec::new();
        for path in &paths {
            let deletion = match std::fs::symlink_metadata(dir.join(path)) {
                Ok(meta) => meta.is_dir() && parents.contains(path.as_str()),
                Err(e) => crate::fs_util::is_missing_or_not_dir(&e),
            };
            let output = if deletion { &mut removed } else { &mut present };
            output.extend_from_slice(path.as_bytes());
            output.push(0);
        }
        let allow_remove = !removed.is_empty();
        removed.extend(present);
        (removed, allow_remove)
    })
    .await
    .map_err(|_| bad("Selected path is unavailable"))
}

fn selected_parents(paths: &[String]) -> HashSet<&str> {
    let selected: HashSet<_> = paths.iter().map(String::as_str).collect();
    let mut parents = HashSet::new();
    for path in paths {
        for (end, _) in path.match_indices('/') {
            if selected.contains(&path[..end]) {
                parents.insert(&path[..end]);
            }
        }
    }
    parents
}

fn chunks(paths: &[String]) -> impl Iterator<Item = &[String]> {
    let mut remaining = paths;
    std::iter::from_fn(move || {
        let mut bytes = 0;
        let count = remaining
            .iter()
            .take(64)
            .take_while(|path| {
                bytes += path.len() + 1;
                bytes <= 8192
            })
            .count();
        let (chunk, rest) = remaining.split_at(count);
        remaining = rest;
        (!chunk.is_empty()).then_some(chunk)
    })
}

// `ls-tree` may show a tree instead of a file at one end of a rename.
// Only exact leaf entries are eligible for restoration.
pub(super) async fn head_entries(dir: &Path, paths: &[String], head: &str) -> Result<Vec<(String, String)>, Error> {
    let mut files = Vec::new();
    for chunk in chunks(paths) {
        let mut args = vec!["ls-tree", "-z", head, "--"];
        args.extend(chunk.iter().map(String::as_str));
        let entries = path_text(run(dir, &args, TWO_MIB).await?.ok()?.bytes)?;
        for record in entries.split_terminator('\0') {
            let (meta, path) = record.split_once('\t').ok_or_else(|| bad("Git read failed"))?;
            if meta.starts_with("040000 ") || !chunk.iter().any(|p| p == path) {
                continue;
            }
            let mut fields = meta.split(' ');
            let mode = fields.next().unwrap_or_default();
            let hash = fields.nth(1).filter(|s| super::sha(s)).ok_or_else(|| bad("Git read failed"))?;
            if !matches!(mode, "100644" | "100755" | "120000" | "160000") {
                return Err(bad("Git read failed"));
            }
            files.push((path.to_owned(), format!("{mode},{hash}")));
        }
    }
    Ok(files)
}

pub(super) async fn check(dir: &Path, paths: &[String], directories: &[String], stage: bool) -> Result<(), Error> {
    let selected: HashSet<_> = paths.iter().map(String::as_str).collect();
    let mut missing = selected.clone();
    let mut folders: HashSet<_> = directories.iter().map(String::as_str).collect();
    let parents = if folders.is_empty() { HashSet::new() } else { selected_parents(paths) };
    for chunk in chunks(paths) {
        let mut args = vec!["ls-files", "--stage", "-t", "-z", "--"];
        args.extend(chunk.iter().map(String::as_str));
        let entries = path_text(run(dir, &args, TWO_MIB).await?.ok()?.bytes)?;
        for record in entries.split_terminator('\0') {
            let (meta, path) = record.split_once('\t').ok_or_else(|| bad("Git read failed"))?;
            if !selected.contains(path) || meta.starts_with("S ") {
                return Err(outside_selection());
            }
            missing.remove(path);
            if meta.starts_with("H 160000 ") || meta.starts_with("M 160000 ") || stage && parents.contains(path) {
                folders.remove(path);
            }
        }
    }
    if !stage && !folders.is_empty() {
        // A removed gitlink or a file renamed into its own subtree can
        // have a directory on disk even though HEAD contains a file.
        for (path, entry) in head_entries(dir, directories, "HEAD").await? {
            if entry.starts_with("160000,") || parents.contains(path.as_str()) {
                folders.remove(path.as_str());
            }
        }
    }
    if !folders.is_empty() {
        return Err(outside_selection());
    }
    if stage && !missing.is_empty() {
        // update-index accepts ignored files. Check new names only: passing an
        // indexed parent here would also enumerate unselected descendants.
        let new: Vec<_> = missing.iter().map(|p| (*p).to_owned()).collect();
        for chunk in chunks(&new) {
            let mut args = vec!["ls-files", "--others", "--exclude-standard", "--directory", "-z", "--"];
            args.extend(chunk.iter().map(String::as_str));
            let entries = path_text(run(dir, &args, TWO_MIB).await?.ok()?.bytes)?;
            for path in entries.split_terminator('\0') {
                missing.remove(path);
            }
        }
        if !missing.is_empty() {
            return Err(outside_selection());
        }
    }
    Ok(())
}
