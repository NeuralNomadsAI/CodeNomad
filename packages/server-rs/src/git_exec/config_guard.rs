//! Passive Git read guards: instead of refusing common repositories
//! (LFS filters, `include`/`includeIf`, `extensions.worktreeConfig`, partial clones,
//! alternates) with 403, passive working-tree reads (`status`, `diff`, worktree clean
//! checks) neutralize every effective `filter.<name>.*` driver across all scopes
//! (system, `~/.gitconfig`, XDG global, repo-local, `config.worktree`, and includes)
//! via `-c filter.<name>.{clean=,smudge=,process=,required=false}`, while `git_exec::command`
//! keeps `core.hooksPath`, `core.fsmonitor=false`, `diff.external=`, `submodule.recurse=false`,
//! and `GIT_NO_LAZY_FETCH=1`.
use super::config_watch::{
    ConfigEnvSnapshot, ConfigStamp, candidate_config_paths, include_if_condition_is_watch_safe, is_null_device,
    locate_git_layout, resolve_include_target, resolve_origin_path, stamp_all, stamps_match,
};
use super::{bad, run};
use crate::Error;
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    ffi::OsString,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
};

const FILTER_CACHE_CAP: usize = 32;
const MAX_FILTER_CONFIG_BYTES: usize = 4 << 20;

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct GuardEnv {
    config: ConfigEnvSnapshot,
    ceiling: Option<OsString>,
    path: Option<OsString>,
    #[cfg(test)]
    dubious_root: Option<OsString>,
}

impl GuardEnv {
    fn current() -> Self {
        Self {
            config: ConfigEnvSnapshot::current(),
            ceiling: std::env::var_os("GIT_CEILING_DIRECTORIES"),
            path: std::env::var_os("PATH"),
            #[cfg(test)]
            dubious_root: std::env::var_os("CNRS_TEST_DUBIOUS_CHECKOUT_ROOT"),
        }
    }

    pub(crate) fn config(&self) -> &ConfigEnvSnapshot {
        &self.config
    }
}

pub(crate) fn capture_guard_env() -> GuardEnv {
    GuardEnv::current()
}

#[derive(Clone)]
struct CachedFilters {
    env: GuardEnv,
    common: PathBuf,
    admin: PathBuf,
    files: Vec<(PathBuf, Option<ConfigStamp>)>,
    /// `Some(flags)` when every watched path was pre-stamped before `git config` and verified
    /// unchanged afterward; `None` remembers newly discovered include paths so the next call
    /// can pre-stamp them without a TOCTOU window.
    flags: Option<Vec<String>>,
}

pub(crate) struct MissContext {
    canonical: PathBuf,
    repo_root: PathBuf,
    env: GuardEnv,
    common: PathBuf,
    admin: PathBuf,
    base_paths: Vec<PathBuf>,
    pre_stamps: Option<BTreeMap<PathBuf, Option<ConfigStamp>>>,
}

pub(crate) enum Lookup {
    Hit(Vec<String>),
    Miss(Option<Box<MissContext>>),
}

static FILTER_CACHE: LazyLock<Mutex<VecDeque<(PathBuf, CachedFilters)>>> =
    LazyLock::new(|| Mutex::new(VecDeque::new()));

#[cfg(test)]
pub(crate) fn clear_filter_cache() {
    FILTER_CACHE.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

pub(crate) fn lookup_or_prepare(dir: &Path) -> Lookup {
    let Ok(canonical) = crate::fs_util::paths::canonicalize(dir) else {
        return Lookup::Miss(None);
    };
    let env = GuardEnv::current();
    let Some((repo_root, common, admin)) = locate_git_layout(&canonical, false) else {
        return Lookup::Miss(None);
    };
    let existing = {
        let guard = FILTER_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        guard.iter().find(|(k, _)| k == &canonical).map(|(_, v)| v.clone())
    };
    if let Some(entry) = &existing
        && entry.env == env
        && entry.common == common
        && entry.admin == admin
        && let Some(flags) = &entry.flags
        && stamps_match(&entry.files)
    {
        let mut guard = FILTER_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(pos) = guard.iter().position(|(k, _)| k == &canonical)
            && let Some(item) = guard.remove(pos)
        {
            guard.push_back(item);
        }
        return Lookup::Hit(flags.clone());
    }
    let base_paths = candidate_config_paths(&common, &admin, &env.config);
    let mut pre_paths = BTreeSet::new();
    if let Some(paths) = &base_paths {
        pre_paths.extend(paths.iter().cloned());
    }
    if let Some(entry) = &existing
        && entry.env == env
        && entry.common == common
        && entry.admin == admin
    {
        pre_paths.extend(entry.files.iter().map(|(p, _)| p.clone()));
    }
    let pre_stamps = if base_paths.is_some() {
        let ordered: Vec<PathBuf> = pre_paths.into_iter().collect();
        stamp_all(&ordered)
    } else {
        None
    };
    Lookup::Miss(Some(Box::new(MissContext {
        canonical,
        repo_root,
        env,
        common,
        admin,
        base_paths: base_paths.unwrap_or_default(),
        pre_stamps,
    })))
}

fn record_filter_key(key: &str, out: &mut BTreeSet<String>) {
    let Some((section, rest)) = key.split_once('.') else { return };
    if !section.eq_ignore_ascii_case("filter") {
        return;
    }
    let Some((name, _var)) = rest.rsplit_once('.') else { return };
    if !name.is_empty() && !name.contains(['\0', '\n', '\r']) {
        out.insert(name.to_owned());
    }
}

fn build_filter_flags(names: BTreeSet<String>) -> Vec<String> {
    let mut flags = Vec::with_capacity(names.len() * 8);
    for name in names {
        flags.push("-c".into());
        flags.push(format!("filter.{name}.clean="));
        flags.push("-c".into());
        flags.push(format!("filter.{name}.smudge="));
        flags.push("-c".into());
        flags.push(format!("filter.{name}.process="));
        flags.push("-c".into());
        flags.push(format!("filter.{name}.required=false"));
    }
    flags
}

/// Parse `git config --show-origin --show-scope --includes --null --list` output, collecting
/// filter driver names and all config files whose stamps must remain unchanged to reuse them.
/// Returns `Ok(watch_ok)` where `watch_ok == false` fails closed (disables caching).
fn parse_origin_listing(
    listing: &str,
    root: Option<&Path>,
    env: Option<&ConfigEnvSnapshot>,
    watched_paths: &mut BTreeSet<PathBuf>,
    names: &mut BTreeSet<String>,
) -> Result<bool, Error> {
    let mut watch_ok = root.is_some() && env.is_some();
    let mut parts = listing.split_terminator('\0');
    while let Some(scope) = parts.next() {
        if scope.is_empty() {
            return Err(bad("Git configuration could not be read"));
        }
        let origin = parts.next().ok_or_else(|| bad("Git configuration could not be read"))?;
        let entry = parts.next().ok_or_else(|| bad("Git configuration could not be read"))?;
        let (key, value) = entry.split_once('\n').unwrap_or((entry, ""));
        let origin_path = if origin == "command line:" {
            None
        } else if let Some(file_path) = origin.strip_prefix("file:") {
            if is_null_device(Path::new(file_path)) {
                None
            } else if let Some(resolved) = root.and_then(|r| resolve_origin_path(r, file_path)) {
                watched_paths.insert(resolved.clone());
                Some(resolved)
            } else {
                watch_ok = false;
                None
            }
        } else {
            watch_ok = false;
            None
        };

        if key.eq_ignore_ascii_case("include.path") {
            if is_null_device(Path::new(value)) {
                // Including the null device cannot load any configuration.
            } else if let Some(target) = env.and_then(|e| resolve_include_target(origin_path.as_deref(), value, e)) {
                watched_paths.insert(target);
            } else {
                watch_ok = false;
            }
        } else if key.as_bytes().get(..10).is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"includeif.")) {
            let lower = key.to_ascii_lowercase();
            if !include_if_condition_is_watch_safe(&lower) {
                watch_ok = false;
            }
            if lower.ends_with(".path") && is_null_device(Path::new(value)) {
                // Including the null device cannot load any configuration.
            } else if lower.ends_with(".path")
                && let Some(target) = env.and_then(|e| resolve_include_target(origin_path.as_deref(), value, e))
            {
                watched_paths.insert(target);
            } else {
                watch_ok = false;
            }
        }

        record_filter_key(key, names);
    }
    Ok(watch_ok)
}

fn evict_cache_key(canonical: &Path) {
    let mut guard = FILTER_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(pos) = guard.iter().position(|(k, _)| k == canonical) {
        guard.remove(pos);
    }
}

fn finish_config_read(listing: &str, miss: Option<Box<MissContext>>) -> Result<Vec<String>, Error> {
    let mut watched_paths: BTreeSet<PathBuf> =
        miss.as_ref().map(|m| m.base_paths.iter().cloned().collect()).unwrap_or_default();
    let mut names = BTreeSet::new();
    let watch_ok = parse_origin_listing(
        listing,
        miss.as_ref().map(|m| m.repo_root.as_path()),
        miss.as_ref().map(|m| &m.env.config),
        &mut watched_paths,
        &mut names,
    )?;
    let flags = build_filter_flags(names);

    if let Some(miss) = miss {
        let miss = *miss;
        let all_paths: Vec<PathBuf> = watched_paths.into_iter().collect();
        if watch_ok
            && let Some(pre) = miss.pre_stamps
            && let Some(post) = stamp_all(&all_paths)
            && pre.iter().all(|(path, stamp)| post.get(path) == Some(stamp))
        {
            let all_prestamped = post.keys().all(|path| pre.contains_key(path));
            let entry = CachedFilters {
                env: miss.env,
                common: miss.common,
                admin: miss.admin,
                files: post.into_iter().collect(),
                flags: all_prestamped.then(|| flags.clone()),
            };
            let mut guard = FILTER_CACHE.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(pos) = guard.iter().position(|(k, _)| k == &miss.canonical) {
                guard.remove(pos);
            }
            while guard.len() >= FILTER_CACHE_CAP {
                guard.pop_front();
            }
            guard.push_back((miss.canonical, entry));
        } else {
            evict_cache_key(&miss.canonical);
        }
    }

    Ok(flags)
}

/// Seed `FILTER_CACHE` from a verified `EffectiveConfig::load` listing whose `verified_files`
/// were pre-stamped before `git config` ran and confirmed unchanged afterward.
pub(crate) fn seed_filter_cache_from_listing(
    canonical_root: &Path,
    common: &Path,
    admin: &Path,
    env: GuardEnv,
    verified_files: &[(PathBuf, Option<ConfigStamp>)],
    listing: &str,
) {
    if GuardEnv::current() != env {
        return;
    }
    let mut watched_paths: BTreeSet<PathBuf> = verified_files.iter().map(|(p, _)| p.clone()).collect();
    let mut names = BTreeSet::new();
    let Ok(watch_ok) =
        parse_origin_listing(listing, Some(canonical_root), Some(&env.config), &mut watched_paths, &mut names)
    else {
        return;
    };
    if !watch_ok || watched_paths.len() != verified_files.len() {
        return;
    }
    let flags = build_filter_flags(names);
    let entry = CachedFilters {
        env,
        common: common.to_path_buf(),
        admin: admin.to_path_buf(),
        files: verified_files.to_vec(),
        flags: Some(flags),
    };
    let mut guard = FILTER_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(pos) = guard.iter().position(|(k, _)| k == canonical_root) {
        guard.remove(pos);
    }
    while guard.len() >= FILTER_CACHE_CAP {
        guard.pop_front();
    }
    guard.push_back((canonical_root.to_path_buf(), entry));
}

pub(crate) async fn finish_lookup(dir: &Path, lookup: Lookup) -> Result<Vec<String>, Error> {
    let miss = match lookup {
        Lookup::Hit(flags) => return Ok(flags),
        Lookup::Miss(miss) => miss,
    };
    let args = ["config", "--show-origin", "--show-scope", "--includes", "--null", "--list"];
    let out = run(dir, &args, MAX_FILTER_CONFIG_BYTES).await?.ok()?;
    let listing = out.text();
    tokio::task::spawn_blocking(move || finish_config_read(&listing, miss))
        .await
        .map_err(|_| bad("Git configuration could not be read"))?
}

/// Collect `-c filter.<name>.{clean,smudge,process,required}` overrides disabling every
/// filter driver defined in effective Git configuration across all scopes (system,
/// `~/.gitconfig`, XDG global, local, `config.worktree`, and includes) so passive
/// working-tree reads never invoke external filter commands referenced by `.gitattributes`.
/// Limit: Git has no single-process `--no-filters` flag that preserves `.gitattributes`
/// `text`/`eol`/`binary` semantics; upgrade to a native flag if Git adds one.
pub async fn filter_disables(dir: &Path) -> Result<Vec<String>, Error> {
    let dir_owned = dir.to_path_buf();
    let lookup = match tokio::task::spawn_blocking(move || lookup_or_prepare(&dir_owned)).await {
        Ok(lookup) => lookup,
        Err(_) => Lookup::Miss(None),
    };
    finish_lookup(dir, lookup).await
}

#[cfg(test)]
fn collect_filter_names(listing: &str, out: &mut BTreeSet<String>) -> Result<(), Error> {
    let mut parts = listing.split('\0');
    while let Some(scope) = parts.next() {
        if scope.is_empty() {
            break;
        }
        let raw = parts.next().ok_or_else(|| bad("Git configuration could not be read"))?;
        record_filter_key(raw, out);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::process::Command;

    fn git(dir: &Path, args: &[&str]) {
        let status = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", if cfg!(windows) { "NUL" } else { "/dev/null" })
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .status()
            .unwrap();
        assert!(status.success(), "{args:?}");
    }

    fn repository(name: &str) -> PathBuf {
        let dir = crate::shared::test_dir(&format!("config-guard-{name}"));
        git(&dir, &["init", "-q"]);
        dir
    }

    #[tokio::test]
    async fn repository_hooks_never_run() {
        let _serial = crate::git_exec::test_git_serial().await;
        let repo = repository("hooks");
        git(&repo, &["config", "user.name", "a"]);
        git(&repo, &["config", "user.email", "a@a"]);
        let marker = repo.join("hook-ran");
        let hook = repo.join(".git").join("hooks").join("pre-commit");
        std::fs::write(&hook, format!("#!/bin/sh\ntouch '{}'\n", marker.to_string_lossy().replace('\\', "/"))).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        // Control: plain Git runs the repository hook.
        git(&repo, &["commit", "--allow-empty", "-q", "-m", "control"]);
        assert!(marker.exists(), "control hook did not run");
        std::fs::remove_file(&marker).unwrap();
        let empty = repo.join("empty-hooks");
        std::fs::create_dir_all(&empty).unwrap();
        std::fs::write(empty.join("pre-commit"), "").unwrap();
        assert!(super::super::empty_hooks(&empty).is_err(), "a non-empty folder is refused");
        std::fs::remove_file(empty.join("pre-commit")).unwrap();
        super::super::empty_hooks(&empty).unwrap();
        let out = run(&repo, &["commit", "--allow-empty", "-q", "-m", "x"], 4096).await.unwrap();
        assert_eq!(out.code, 0);
        assert!(!marker.exists());
        let _ = std::fs::remove_dir_all(repo);
    }

    #[test]
    fn filter_discovery_covers_all_scopes_including_xdg_local_worktree_and_includes() {
        let mut names = std::collections::BTreeSet::new();
        collect_filter_names(
            "system\0filter.lfs.clean\0global\0filter.My.Custom.smudge\0local\0filter.repo.clean\0worktree\0filter.wt.process\0global\0core.bare\0global\0filter.lfs.process\0",
            &mut names,
        )
        .unwrap();
        assert_eq!(names, ["My.Custom", "lfs", "repo", "wt"].into_iter().map(str::to_owned).collect());
        assert_eq!(collect_filter_names("global", &mut names).unwrap_err().0, axum::http::StatusCode::BAD_REQUEST);

        // Verify real `git config --show-scope --includes --name-only -z --list` discovers
        // filters from XDG global config alongside `~/.gitconfig`, local config, `include.path`,
        // and `extensions.worktreeConfig` (`config.worktree`).
        let env_root = crate::shared::test_dir("config-guard-all-scopes");
        let home = env_root.join("home");
        let xdg = env_root.join("xdg");
        let repo = env_root.join("repo");
        let extra = env_root.join("included.gitconfig");
        std::fs::create_dir_all(xdg.join("git")).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q"]);
        std::fs::write(home.join(".gitconfig"), "[user]\n\tname = Host\n").unwrap();
        std::fs::write(xdg.join("git").join("config"), "[filter \"xdgonly\"]\n\tclean = cat\n").unwrap();
        std::fs::write(&extra, "[filter \"incfilter\"]\n\tsmudge = cat\n").unwrap();
        git(&repo, &["config", "filter.localfilter.clean", "cat"]);
        git(&repo, &["config", "include.path", &extra.to_string_lossy().replace('\\', "/")]);
        git(&repo, &["config", "extensions.worktreeConfig", "true"]);
        git(&repo, &["config", "--worktree", "filter.wtfilter.process", "cat"]);

        let out = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["config", "--show-scope", "--includes", "--name-only", "-z", "--list"])
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .env("XDG_CONFIG_HOME", &xdg)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env_remove("GIT_CONFIG_GLOBAL")
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let mut found = std::collections::BTreeSet::new();
        collect_filter_names(&String::from_utf8_lossy(&out.stdout), &mut found).unwrap();
        for expected in ["xdgonly", "incfilter", "localfilter", "wtfilter"] {
            assert!(found.contains(expected), "missing filter {expected} in {found:?}");
        }
        let _ = std::fs::remove_dir_all(env_root);
    }

    #[tokio::test]
    async fn filter_disables_caches_by_file_stamps_and_invalidates_on_config_edit() {
        use crate::worktrees::fence_test_trace::REQUEST;
        use std::sync::{Arc, Mutex as StdMutex};

        let _serial = crate::git_exec::test_git_serial().await;
        clear_filter_cache();
        let base = crate::shared::test_dir("config-guard-stamp-cache");
        let repo = base.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q"]);
        git(&repo, &["config", "filter.first.clean", "cat"]);

        let run_counted = |dir: &Path, tag: &'static str| {
            let dir = dir.to_path_buf();
            async move {
                let trace = Arc::new(StdMutex::new(Vec::new()));
                let flags = REQUEST.scope((tag, trace.clone()), filter_disables(&dir)).await.unwrap();
                let expected = format!("{tag} git command config");
                let count = trace.lock().unwrap().iter().filter(|line| line.as_str() == expected).count();
                (flags, count)
            }
        };

        // 1. Cold call spawns `git config`; immediate repeat hits file-stamp cache with 0 spawns.
        let (flags1, calls1) = run_counted(&repo, "cold").await;
        assert_eq!(calls1, 1);
        assert!(flags1.iter().any(|f| f == "filter.first.clean="));
        let (flags2, calls2) = run_counted(&repo, "warm").await;
        assert_eq!(calls2, 0, "unchanged config files must reuse cached filter flags without spawning git");
        assert_eq!(flags2, flags1);

        // 2. Editing `.git/config` invalidates the cached entry immediately.
        git(&repo, &["config", "filter.second.smudge", "cat"]);
        let (flags3, calls3) = run_counted(&repo, "edited").await;
        assert_eq!(calls3, 1, "editing repo config must invalidate cache");
        assert!(flags3.iter().any(|f| f == "filter.second.smudge="));
        let (flags4, calls4) = run_counted(&repo, "warm-after-edit").await;
        assert_eq!(calls4, 0);
        assert_eq!(flags4, flags3);

        // 2b. Opening a nested subfolder resolves relative `file:.git/config` origins against
        //     the repository root so the second call hits the file-stamp cache.
        let sub = repo.join("nested");
        std::fs::create_dir_all(&sub).unwrap();
        let (sub1, sub_calls1) = run_counted(&sub, "sub-cold").await;
        assert_eq!(sub_calls1, 1);
        assert_eq!(sub1, flags4);
        let (sub2, sub_calls2) = run_counted(&sub, "sub-warm").await;
        assert_eq!(sub_calls2, 0, "relative file:.git/config origins must resolve against repo root for subfolders");
        assert_eq!(sub2, sub1);

        // 3. `include.path` target is pre-stamped before caching and invalidates when modified.
        let included = base.join("included.gitconfig");
        std::fs::write(&included, "[filter \"incfilter\"]\n\tclean = cat\n").unwrap();
        git(&repo, &["config", "include.path", &included.to_string_lossy().replace('\\', "/")]);
        let (inc1, inc_calls1) = run_counted(&repo, "inc-discover").await;
        assert_eq!(inc_calls1, 1);
        assert!(inc1.iter().any(|f| f == "filter.incfilter.clean="));
        let (inc2, inc_calls2) = run_counted(&repo, "inc-prestamp").await;
        assert_eq!(inc_calls2, 1, "newly discovered include target must pre-stamp before serving cached flags");
        assert_eq!(inc2, inc1);
        let (inc3, inc_calls3) = run_counted(&repo, "inc-hit").await;
        assert_eq!(inc_calls3, 0, "pre-stamped include target must hit cache when unchanged");
        assert_eq!(inc3, inc1);

        std::fs::write(&included, "[filter \"incfilter\"]\n\tclean = cat\n[filter \"incfilter2\"]\n\tprocess = cat\n")
            .unwrap();
        let (inc4, inc_calls4) = run_counted(&repo, "inc-edited").await;
        assert_eq!(inc_calls4, 1, "editing included config file must invalidate cache");
        assert!(inc4.iter().any(|f| f == "filter.incfilter2.process="));

        // 4. Non-watch-safe `includeIf "onbranch:..."` fails closed (never serves cached flags).
        let branch_inc = base.join("branch.gitconfig");
        std::fs::write(&branch_inc, "[filter \"brfilter\"]\n\tclean = cat\n").unwrap();
        git(&repo, &["config", "includeIf.onbranch:main.path", &branch_inc.to_string_lossy().replace('\\', "/")]);
        let (_, br_calls1) = run_counted(&repo, "onbranch-1").await;
        let (_, br_calls2) = run_counted(&repo, "onbranch-2").await;
        assert_eq!(br_calls1, 1);
        assert_eq!(br_calls2, 1, "onbranch includeIf must fail closed and never serve cached flags");

        let _ = std::fs::remove_dir_all(base);
    }

    #[tokio::test]
    async fn seed_filter_cache_from_listing_serves_hit_without_spawning_git() {
        let _serial = crate::git_exec::test_git_serial().await;
        clear_filter_cache();
        let repo = repository("seeded-hit");
        let canonical = crate::fs_util::paths::canonicalize(&repo).unwrap();
        let (_, common, admin) = locate_git_layout(&canonical, false).unwrap();
        let env = capture_guard_env();
        let paths = candidate_config_paths(&common, &admin, env.config()).unwrap();
        let verified: Vec<_> = stamp_all(&paths).unwrap().into_iter().collect();
        let listing = format!("local\0file:{}\0filter.seeded.clean\ncat\0", common.join("config").display());

        seed_filter_cache_from_listing(&canonical, &common, &admin, env, &verified, &listing);
        match lookup_or_prepare(&canonical) {
            Lookup::Hit(flags) => assert!(flags.iter().any(|f| f == "filter.seeded.clean=")),
            Lookup::Miss(_) => panic!("seeded listing must serve a warm FILTER_CACHE hit"),
        }
        let _ = std::fs::remove_dir_all(repo);
    }

    #[test]
    fn origin_parser_fails_closed_on_non_stampable_origin_or_include() {
        let base = crate::shared::test_dir("config-guard-origin-parse");
        let env = ConfigEnvSnapshot::current();

        // Non-file origin (`blob:`) still collects filter names but fails closed on watch_ok.
        let mut watched = BTreeSet::new();
        let mut names = BTreeSet::new();
        let ok = parse_origin_listing(
            "local\0blob:deadbeef\0filter.fromblob.clean\ncat\0",
            Some(&base),
            Some(&env),
            &mut watched,
            &mut names,
        )
        .unwrap();
        assert!(!ok, "non-file origin must disable caching");
        assert!(names.contains("fromblob"));

        // Rejected relative parent-escape include fails closed on watch_ok.
        let cfg = base.join("config");
        std::fs::write(&cfg, "[user]\n\tname = a\n").unwrap();
        let mut watched2 = BTreeSet::new();
        let mut names2 = BTreeSet::new();
        let ok2 = parse_origin_listing(
            &format!("local\0file:{}\0include.path\n../escape.gitconfig\0", cfg.display()),
            Some(&base),
            Some(&env),
            &mut watched2,
            &mut names2,
        )
        .unwrap();
        assert!(!ok2, "unwatchable include.path target must disable caching");

        // Truncated listing returns BAD_REQUEST.
        let mut watched3 = BTreeSet::new();
        let mut names3 = BTreeSet::new();
        let err = parse_origin_listing("local\0file:/tmp/x\0", Some(&base), Some(&env), &mut watched3, &mut names3)
            .unwrap_err();
        assert_eq!(err.0, axum::http::StatusCode::BAD_REQUEST);

        let _ = std::fs::remove_dir_all(base);
    }
}
