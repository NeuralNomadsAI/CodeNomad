//! `GET /api/workspaces/:id/files/search`, ported from the reference route
//! (`server/routes/workspaces.ts`), `manager.searchFiles` and
//! `filesystem/search.ts`. The root is the file browser's (`browser_root`:
//! lexical admission (M2), then a folder of an owned checkout). Links and
//! junctions are followed like `fs.stat`, outside
//! the project included; a branch never re-enters a directory it already
//! traverses (`realpath` of its ancestors). Ignored names, `.git` included,
//! are skipped as in the reference.
mod cache;
mod fuzzy;
pub mod query;

pub fn routes() -> axum::Router<Shared> {
    axum::Router::new().route("/api/workspaces/{id}/files/search", axum::routing::get(route))
}

use crate::{Shared, error};
use axum::{
    Json,
    extract::{Path as Route, RawQuery, State},
    http::{StatusCode as Status, header},
    response::{IntoResponse, Response},
};
use cache::{BUSY_MESSAGE, Cache, Entry, Failure, LinkedRoots};
use jiff::Timestamp;
use std::{
    path::{Path, PathBuf},
    rc::Rc,
    sync::LazyLock,
    time::{SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

const DEFAULT_LIMIT: usize = 100;
const MAX_LIMIT: usize = 200;
const MAX_CANDIDATES: usize = 8000;
const VCS_DIRECTORIES: [&str; 3] = [".git", ".hg", ".svn"];
const DEFAULT_IGNORED_DIRECTORIES: [&str; 8] =
    ["node_modules", "dist", "build", ".next", ".nuxt", ".turbo", ".cache", "coverage"];

static CACHE: LazyLock<Cache> = LazyLock::new(Cache::default);

pub(crate) fn file_saved(path: &Path, target: &Path) {
    use crate::fs_util::{ignore::ignore_file_scope, paths::under};
    let ignore_scope_a = ignore_file_scope(path).map(|(dir, _)| dir);
    let ignore_scope_b = ignore_file_scope(target).map(|(dir, _)| dir);
    CACHE.invalidate(|root| {
        under(root, path)
            || under(root, target)
            || ignore_scope_a.is_some_and(|dir| under(dir, root))
            || ignore_scope_b.is_some_and(|dir| under(dir, root))
    });
}

pub(crate) fn invalidate_all() {
    CACHE.invalidate(|_| true);
}

pub async fn route(
    State(app): State<Shared>,
    Route(id): Route<String>,
    RawQuery(raw): RawQuery,
) -> Result<Response, crate::Error> {
    let query = query::parse(raw.as_deref()).map_err(|message| error(Status::BAD_REQUEST, &message))?;
    let root = browser_root(&app, &id, query.directory.as_deref()).await?;
    let owners = owners(&app, &root);
    let kind = query.kind.unwrap_or("all");
    let app_for_pref = app.clone();
    let respect_gitignore =
        tokio::task::spawn_blocking(move || app_for_pref.settings.respect_gitignore()).await.unwrap_or(false);
    Ok(
        match search(&CACHE, root, &query.q, query.limit, kind, query.refresh == Some(true), respect_gitignore, owners)
            .await
        {
            Ok(entries) => Json(entries).into_response(),
            Err(Failure::Busy) => (
                Status::SERVICE_UNAVAILABLE,
                [(header::RETRY_AFTER, "1"), (header::CONTENT_TYPE, "text/plain")],
                BUSY_MESSAGE,
            )
                .into_response(),
            Err(Failure::Failed(message)) => error(Status::BAD_REQUEST, &message).into_response(),
        },
    )
}

/// `fileBrowserRoot`: the workspace folder, or `resolveOwnedWorktree(directory).directory`
/// (the real or virtual requested folder inside an owned checkout, `worktrees::ownership`, which
/// admits it lexically under the server root (M2) before any disk access).
async fn browser_root(app: &crate::App, id: &str, directory: Option<&str>) -> Result<PathBuf, crate::Error> {
    let workspace = app.workspace(id)?;
    let Some(directory) = directory else { return Ok(workspace.path) };
    match crate::worktrees::ownership::resolve(app, &workspace, directory).await {
        Some(owned) => Ok(PathBuf::from(owned.directory)),
        None => Err(error(Status::BAD_REQUEST, "Directory is not owned by this workspace")),
    }
}

/// Workspaces open on `root`, whose reservation or removal clears its cache.
fn owners(app: &crate::App, root: &Path) -> Vec<Uuid> {
    let mut ids: Vec<Uuid> =
        app.inner.lock().unwrap().workspaces.iter().filter(|w| w.path == root).map(|w| w.id).collect();
    ids.sort();
    ids
}

/// `searchWorkspaceFiles` after the query's validation (`q` trimmed, non-empty).
#[allow(clippy::too_many_arguments)]
async fn search(
    cache: &Cache,
    root: PathBuf,
    q: &str,
    limit: Option<u32>,
    kind: &'static str,
    refresh: bool,
    respect_gitignore: bool,
    owners: Vec<Uuid>,
) -> Result<Vec<Entry>, Failure> {
    let limit = match limit.map(|l| l as usize) {
        None | Some(0) => DEFAULT_LIMIT,
        Some(l) => l.clamp(1, MAX_LIMIT),
    };
    let scope = if respect_gitignore {
        format!("{kind}\0gi\0{}", q.to_lowercase())
    } else {
        format!("{kind}\0{}", q.to_lowercase())
    };
    cache.observe(&root, &owners);
    let cached = if refresh { None } else { cache.get(&root, &scope, &owners, cache::now_ms()) };
    let entries = match cached {
        Some(entries) => entries,
        None => {
            let (scan_root, query) = (root.clone(), q.to_owned());
            let build = move |links| async move {
                tokio::task::spawn_blocking(move || collect(&scan_root, &query, kind, respect_gitignore, &links))
                    .await
                    .map_err(|e| e.to_string())
            };
            cache.refresh(&root, &scope, owners, None, build).await?
        }
    };
    let candidates: Vec<(&Entry, String)> =
        entries.iter().filter(|e| kind == "all" || e.kind == kind).map(|e| (e, e.path.to_lowercase())).collect();
    if candidates.is_empty() {
        return Ok(Vec::new());
    }
    let matches = fuzzy::go(&fuzzy::search(q), candidates.iter().map(|(_, key)| key.as_str()), limit);
    Ok(matches.into_iter().map(|(i, _)| candidates[i].0.clone()).collect())
}

struct Branch {
    identity: String,
    parent: Option<Rc<Branch>>,
}
impl Branch {
    fn contains(mut node: Option<&Rc<Branch>>, identity: &str) -> bool {
        while let Some(branch) = node {
            if branch.identity == identity {
                return true;
            }
            node = branch.parent.as_ref();
        }
        false
    }
}

/// `normalizeDirectoryIdentity(realpath(dir))`.
fn identity(real: &Path) -> String {
    let path = real.to_string_lossy();
    if cfg!(windows) { path.to_lowercase() } else { path.into_owned() }
}

fn is_vcs_dir(name: &str) -> bool {
    VCS_DIRECTORIES.iter().any(|ignored| name.eq_ignore_ascii_case(ignored))
}

fn is_default_ignored_dir(name: &str) -> bool {
    DEFAULT_IGNORED_DIRECTORIES.iter().any(|ignored| name.eq_ignore_ascii_case(ignored))
}

enum DirEntryKind {
    Dir(Option<std::fs::Metadata>),
    File(Option<std::fs::Metadata>),
    Follow,
}

/// Classify a directory entry without extra `stat` syscalls for regular files and directories,
/// while forcing a `metadata` follow for symlinks and Windows reparse points (matching `fs.stat`).
fn classify_entry(entry: &std::fs::DirEntry) -> DirEntryKind {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        match entry.metadata() {
            Ok(meta) if meta.file_attributes() & 0x400 != 0 => DirEntryKind::Follow,
            Ok(meta) if meta.file_attributes() & 0x10 != 0 => DirEntryKind::Dir(Some(meta)),
            Ok(meta) => DirEntryKind::File(Some(meta)),
            Err(_) => DirEntryKind::Follow,
        }
    }
    #[cfg(not(windows))]
    match entry.file_type() {
        Ok(t) if t.is_symlink() => DirEntryKind::Follow,
        Ok(t) if t.is_dir() => DirEntryKind::Dir(None),
        Ok(t) if t.is_file() => DirEntryKind::File(None),
        _ => DirEntryKind::Follow,
    }
}

/// Directory entries in `readdir` order: libuv sorts them on Unix (`strcmp`).
fn read_names(dir: &Path) -> Option<(Vec<(std::ffi::OsString, DirEntryKind)>, crate::fs_util::ignore::DirIgnoreHints)> {
    let mut names = Vec::new();
    let mut hints = crate::fs_util::ignore::DirIgnoreHints::default();
    for entry in std::fs::read_dir(dir).ok()? {
        let entry = entry.ok()?;
        let file_name = entry.file_name();
        if let Some(name) = file_name.to_str() {
            hints.observe(name);
        }
        names.push((file_name, classify_entry(&entry)));
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        names.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    }
    Some((names, hints))
}

/// `collectCandidates`: depth-first from the end of the queue, pre-filtered by `fuzzysort.single`.
fn collect(root: &Path, query: &str, filter: &str, respect_gitignore: bool, links: &LinkedRoots) -> Vec<Entry> {
    use crate::fs_util::ignore::{Decision, IgnoreLayer};
    let prepared = fuzzy::search(query);
    let ancestor_layer = IgnoreLayer::for_ancestors(root, respect_gitignore, true);
    let mut queue = vec![(String::new(), None, true, ancestor_layer)];
    let mut entries = Vec::new();
    let mut path_buf = String::new();
    while entries.len() < MAX_CANDIDATES {
        let Some((relative_dir, ancestors, linked, parent_layer)) = queue.pop() else { break };
        let Ok(absolute_dir) = crate::fs_util::paths::canonicalize(root.join(&relative_dir)) else { continue };
        if linked && !absolute_dir.starts_with(root) {
            links.record(&absolute_dir);
        }
        let real = identity(&absolute_dir);
        if Branch::contains(ancestors.as_ref(), &real) {
            continue;
        }
        let branch = Rc::new(Branch { identity: real, parent: ancestors });
        let Some((names, hints)) = read_names(&absolute_dir) else { continue };
        let layer =
            IgnoreLayer::enter_dir_hints(parent_layer, &relative_dir, &absolute_dir, respect_gitignore, true, hints);
        path_buf.clear();
        if !relative_dir.is_empty() {
            path_buf.push_str(&relative_dir);
            path_buf.push('/');
        }
        let prefix_len = path_buf.len();
        for (os_name, entry_kind) in names {
            // Node decodes an unpaired surrogate to U+FFFD and its `stat` then fails.
            let Some(name) = os_name.to_str() else { continue };
            if matches!(entry_kind, DirEntryKind::Dir(_)) && is_vcs_dir(name) {
                continue;
            }
            // Only the separators we insert are structural; keep each directory entry verbatim.
            path_buf.truncate(prefix_len);
            path_buf.push_str(name);
            let path = path_buf.as_str();
            let mut dir_decision = None;
            if matches!(entry_kind, DirEntryKind::Dir(_)) {
                let decision = IgnoreLayer::check(layer.as_ref(), path, true);
                if decision == Decision::Ignored || (decision == Decision::None && is_default_ignored_dir(name)) {
                    continue;
                }
                dir_decision = Some(decision);
            }
            let linked = matches!(entry_kind, DirEntryKind::Follow);
            let (is_dir, meta_opt) = match entry_kind {
                DirEntryKind::Dir(meta) => (true, meta),
                DirEntryKind::File(meta) => (false, meta),
                DirEntryKind::Follow => match std::fs::metadata(absolute_dir.join(&os_name)) {
                    Ok(meta) => (meta.is_dir(), Some(meta)),
                    // A matching dangling file link still depends on a future PUT.
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => (false, None),
                    Err(_) => continue,
                },
            };
            if is_dir && is_vcs_dir(name) {
                continue;
            }
            let decision = dir_decision.unwrap_or_else(|| IgnoreLayer::check(layer.as_ref(), path, is_dir));
            if decision == Decision::Ignored {
                continue;
            }
            let skip_default_dir = is_dir && decision == Decision::None && is_default_ignored_dir(name);
            if is_dir && !skip_default_dir {
                queue.push((path.to_owned(), Some(branch.clone()), linked, layer.clone()));
            }
            let kind = if is_dir { "directory" } else { "file" };
            if !(filter == "all" || kind == filter) {
                continue;
            }
            if !fuzzy::matches(&prepared, path) {
                continue;
            }
            let meta = if linked && !is_dir {
                // Only matching file links need a separate target and a post-registration stat.
                let Ok(real) = crate::fs_util::links::write_target(absolute_dir.join(&os_name), true, false) else {
                    continue;
                };
                if !real.starts_with(root) {
                    links.record(&real);
                }
                std::fs::metadata(real).ok()
            } else {
                meta_opt.or_else(|| std::fs::metadata(absolute_dir.join(&os_name)).ok())
            };
            let Some(meta) = meta else { continue };
            entries.push(Entry {
                name: name.to_owned(),
                absolute_path: resolve(root, path),
                path: path.to_owned(),
                kind,
                size: (!is_dir).then(|| meta.len()),
                modified_at: iso(meta.modified().unwrap_or(UNIX_EPOCH)),
            });
            if entries.len() >= MAX_CANDIDATES {
                break;
            }
        }
    }
    entries
}

/// `path.resolve(root, relative)` for an absolute local root.
fn resolve(root: &Path, relative: &str) -> String {
    let root = root.to_string_lossy();
    #[cfg(windows)]
    let (prefix, rest, sep, seps): (&str, &str, &str, &[char]) = {
        let at = if root.as_bytes().get(1) == Some(&b':') { 2 } else { 0 };
        (&root[..at], &root[at..], "\\", &['\\', '/'])
    };
    #[cfg(not(windows))]
    let (prefix, rest, sep, seps): (&str, &str, &str, &[char]) = ("", &root[..], "/", &['/']);
    let mut parts: Vec<&str> = Vec::new();
    for segment in rest.split(seps).chain(relative.split(seps)) {
        match segment {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    format!("{prefix}{sep}{}", parts.join(sep))
}

/// `stats.mtime.toISOString()`: Node rounds `mtimeMs` to the millisecond.
fn iso(time: SystemTime) -> String {
    let ms = match time.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs() as f64 * 1e3 + d.subsec_nanos() as f64 / 1e6,
        Err(e) => -(e.duration().as_secs() as f64 * 1e3 + e.duration().subsec_nanos() as f64 / 1e6),
    };
    let up = ms.ceil();
    let rounded = if up - 0.5 > ms { up - 1.0 } else { up };
    crate::shared::time::rfc3339_millis(Timestamp::from_millisecond(rounded as i64).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        crate::shared::test_dir(&format!("search-{name}"))
    }
    fn link_dir(target: &Path, link: &Path) {
        #[cfg(windows)]
        assert!(
            std::process::Command::new("cmd")
                .args(["/c", "mklink", "/J"])
                .arg(link)
                .arg(target)
                .output()
                .unwrap()
                .status
                .success()
        );
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, link).unwrap();
    }

    #[tokio::test]
    async fn finds_a_matching_file_after_more_than_8000_non_matching_entries() {
        let workspace = temp("many");
        std::fs::create_dir(workspace.join("a")).unwrap();
        std::fs::create_dir(workspace.join("b")).unwrap();
        let (names, _) = read_names(&workspace).unwrap();
        let (target_dir, filler_dir) = (workspace.join(&names[0].0), workspace.join(&names[1].0));
        for index in 0..8_001 {
            std::fs::write(filler_dir.join(format!("filler-{index}.txt")), "").unwrap();
        }
        std::fs::write(target_dir.join("unique-search-target.txt"), "").unwrap();
        let cache = Cache::default();
        let found =
            search(&cache, workspace.clone(), "unique-search-target", None, "file", true, false, vec![]).await.unwrap();
        assert!(found.iter().any(|e| e.name == "unique-search-target.txt"));
        search(&cache, workspace.clone(), "filler", None, "file", true, false, vec![]).await.unwrap();
        assert_eq!(cache.get(&workspace, "file\0filler", &[], cache::now_ms()).unwrap().len(), 8_000);
        let _ = std::fs::remove_dir_all(workspace);
    }

    #[tokio::test]
    async fn does_not_revisit_directory_links_and_indexes_real_and_linked_paths() {
        let cyclic = temp("cycle");
        link_dir(&cyclic, &cyclic.join("cycle"));
        let cache = Cache::default();
        assert!(
            search(&cache, cyclic.clone(), "not-present", None, "all", true, false, vec![]).await.unwrap().is_empty()
        );
        let cycles = collect(&cyclic, "cycle", "all", false, &LinkedRoots::default());
        assert_eq!(
            cycles.iter().map(|e| e.path.as_str()).collect::<Vec<_>>(),
            ["cycle"],
            "the link is listed once, not entered"
        );
        let linked = temp("link");
        std::fs::create_dir(linked.join("b")).unwrap();
        std::fs::write(linked.join("b").join("needle.txt"), "").unwrap();
        link_dir(&linked.join("b"), &linked.join("a"));
        let via_link = search(&cache, linked.clone(), "a/needle", None, "file", true, false, vec![]).await.unwrap();
        let via_real = search(&cache, linked.clone(), "b/needle", None, "file", true, false, vec![]).await.unwrap();
        assert!(via_link.iter().any(|e| e.path == "a/needle.txt"));
        assert!(via_real.iter().any(|e| e.path == "b/needle.txt"));
        let _ = (std::fs::remove_dir_all(cyclic), std::fs::remove_dir_all(linked));
    }

    #[tokio::test]
    async fn ignores_tooling_directories_and_shapes_entries_like_the_reference() {
        let root = temp("shape");
        for dir in [".git", "Node_Modules", "src"] {
            std::fs::create_dir(root.join(dir)).unwrap();
        }
        std::fs::write(root.join(".git").join("needle"), "").unwrap();
        std::fs::write(root.join("Node_Modules").join("needle"), "").unwrap();
        std::fs::write(root.join("src").join("Needle.TS"), "12345").unwrap();
        let found = search(&Cache::default(), root.clone(), "needle", None, "all", false, false, vec![]).await.unwrap();
        assert_eq!(found.len(), 1);
        let entry = &found[0];
        assert_eq!(
            (entry.name.as_str(), entry.path.as_str(), entry.kind, entry.size),
            ("Needle.TS", "src/Needle.TS", "file", Some(5))
        );
        assert_eq!(entry.absolute_path, root.join("src").join("Needle.TS").to_string_lossy());
        assert!(entry.modified_at.ends_with('Z') && entry.modified_at.len() == 24);
        let dirs =
            search(&Cache::default(), root.clone(), "src", None, "directory", false, false, vec![]).await.unwrap();
        assert_eq!(serde_json::to_value(&dirs[0]).unwrap().get("size"), None, "directories carry no size");
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn respects_dot_ignore_and_optional_gitignore_with_negations() {
        let root = temp("ignore-rules");
        for dir in ["generated", "partial", "gitignored_dir", "dist", "src"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        std::fs::write(root.join(".gitignore"), "gitignored_dir/\n*.secret\n.env\n").unwrap();
        std::fs::write(root.join(".ignore"), "generated/\npartial/*\n!partial/keep-needle.txt\n!.env\n!dist/\n")
            .unwrap();
        std::fs::write(root.join("generated").join("drop-needle.txt"), "").unwrap();
        std::fs::write(root.join("partial").join("drop-needle.txt"), "").unwrap();
        std::fs::write(root.join("partial").join("keep-needle.txt"), "").unwrap();
        std::fs::write(root.join("gitignored_dir").join("git-needle.txt"), "").unwrap();
        std::fs::write(root.join("dist").join("dist-needle.txt"), "").unwrap();
        std::fs::write(root.join("src").join("src-needle.txt"), "").unwrap();
        std::fs::write(root.join("app.secret"), "").unwrap();
        std::fs::write(root.join(".env"), "").unwrap();

        let cache = Cache::default();
        // Default (`respect_gitignore = false`): `.ignore` applies (skipping `generated/` and
        // `partial/drop-needle.txt`, keeping `!partial/keep-needle.txt` and `!dist/`), while
        // `.gitignore`-only entries stay searchable.
        let without_gi = search(&cache, root.clone(), "needle", None, "file", false, false, vec![]).await.unwrap();
        let paths_without: Vec<&str> = without_gi.iter().map(|e| e.path.as_str()).collect();
        assert!(paths_without.contains(&"src/src-needle.txt"), "{paths_without:?}");
        assert!(paths_without.contains(&"partial/keep-needle.txt"), "{paths_without:?}");
        assert!(paths_without.contains(&"dist/dist-needle.txt"), "{paths_without:?}");
        assert!(paths_without.contains(&"gitignored_dir/git-needle.txt"), "{paths_without:?}");
        assert!(!paths_without.contains(&"generated/drop-needle.txt"), "{paths_without:?}");
        assert!(!paths_without.contains(&"partial/drop-needle.txt"), "{paths_without:?}");

        // With `respect_gitignore = true`: `.gitignore` also excludes `gitignored_dir/` and
        // `*.secret`, while `.ignore` negation `!.env` still overrides `.gitignore`.
        let with_gi = search(&cache, root.clone(), "needle", None, "file", false, true, vec![]).await.unwrap();
        let paths_with: Vec<&str> = with_gi.iter().map(|e| e.path.as_str()).collect();
        assert!(!paths_with.contains(&"gitignored_dir/git-needle.txt"), "{paths_with:?}");
        assert!(paths_with.contains(&"partial/keep-needle.txt"), "{paths_with:?}");
        assert!(paths_with.contains(&"dist/dist-needle.txt"), "{paths_with:?}");

        let secrets = search(&cache, root.clone(), "secret", None, "file", false, true, vec![]).await.unwrap();
        assert!(secrets.is_empty(), "{secrets:?}");
        let env = search(&cache, root.clone(), ".env", None, "file", false, true, vec![]).await.unwrap();
        assert!(env.iter().any(|e| e.path == ".env"), "{env:?}");

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn rounds_modification_times_like_node() {
        let at = |ms: u64, ns: u32| {
            UNIX_EPOCH + std::time::Duration::from_millis(ms) + std::time::Duration::from_nanos(ns as u64)
        };
        assert_eq!(iso(at(1_700_000_000_000, 499_200)), "2023-11-14T22:13:20.000Z");
        assert_eq!(iso(at(1_700_000_000_000, 600_000)), "2023-11-14T22:13:20.001Z");
        assert_eq!(iso(at(1_700_000_000_999, 600_000)), "2023-11-14T22:13:21.000Z");
    }
}
