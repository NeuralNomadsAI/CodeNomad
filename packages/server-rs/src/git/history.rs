//! Commit history and one commit's changed files with their contents.
use super::{
    TWO_MIB, bad, path_text, repo_target, run, run_prefix, run_with_stdin, sha,
    status_read::{changes, mime},
};
use crate::{Error, Shared, files, worktrees::linked::Tree};
use axum::{
    Json,
    extract::{Path as Route, Query, State},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::Path;

async fn git(dir: &Path, args: &[&str]) -> Result<String, Error> {
    Ok(run(dir, args, TWO_MIB).await?.ok()?.text())
}

async fn git_paths(dir: &Path, args: &[&str]) -> Result<String, Error> {
    path_text(run(dir, args, TWO_MIB).await?.ok()?.bytes)
}
fn check_alternates(common: &Path) -> bool {
    let alternates = common.join("objects").join("info").join("alternates");
    match std::fs::symlink_metadata(alternates) {
        Ok(_) => true,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        // Fail closed on permission or I/O errors: require reachability proof unless absence is confirmed.
        Err(_) => true,
    }
}
async fn has_alternates(dir: &Path, tree: &Tree) -> Result<bool, Error> {
    let tree_check = tree.clone();
    let opened = dir.to_path_buf();
    let live_result = tokio::task::spawn_blocking(move || {
        tree_check.layout_live_for(&opened).then(|| check_alternates(tree_check.common_dir()))
    })
    .await
    .ok()
    .flatten();
    if let Some(present) = live_result {
        return Ok(present);
    }
    let common = git(dir, &["rev-parse", "--path-format=absolute", "--git-common-dir"]).await?;
    let common = std::path::PathBuf::from(common.trim());
    Ok(tokio::task::spawn_blocking(move || check_alternates(&common)).await.unwrap_or(true))
}
async fn ensure_commit_reachable(dir: &Path, tree: &Tree, commit: &str, err_msg: &str) -> Result<String, Error> {
    let alt_before = has_alternates(dir, tree).await?;
    let verify = run(dir, &["rev-parse", "--verify", "--quiet", &format!("{commit}^{{commit}}")], 1024).await?;
    if verify.code != 0 {
        return Err(bad(err_msg));
    }
    let resolved = verify.text().trim().to_owned();
    if !sha(&resolved) {
        return Err(bad(err_msg));
    }
    if !alt_before && !has_alternates(dir, tree).await? {
        return Ok(resolved);
    }
    let on_head = run(dir, &["merge-base", "--is-ancestor", &resolved, "HEAD"], 1024).await?;
    if on_head.code == 0 {
        return Ok(resolved);
    }
    let on_ref =
        run(dir, &["for-each-ref", &format!("--contains={resolved}"), "--count=1", "--format=%(refname)"], 4096)
            .await?;
    if on_ref.code == 0 && !on_ref.bytes.is_empty() {
        return Ok(resolved);
    }
    // Preserve pinned history pagination anchors AND every ancestor commit shown on those pages
    // after a local rebase/reset in shared clones by checking ancestry against this worktree's
    // HEAD reflog tips.
    let reflog = run(dir, &["log", "--no-show-signature", "-g", "--format=%H", "HEAD"], TWO_MIB).await?;
    if reflog.code == 0 {
        let mut tips = std::collections::HashSet::new();
        let mut stdin = String::with_capacity(resolved.len() + 128);
        stdin.push_str(&resolved);
        stdin.push('\n');
        for line in reflog.text().lines() {
            let tip = line.trim();
            if sha(tip) && tips.insert(tip.to_owned()) {
                stdin.push('^');
                stdin.push_str(tip);
                stdin.push('\n');
            }
        }
        if !tips.is_empty() {
            // Omit `--ignore-missing` so a missing candidate `<resolved>` fails closed (exit 128)
            // rather than producing an empty stdout that could be mistaken for ancestry.
            let check = run_with_stdin(dir, &["rev-list", "--max-count=1", "--stdin"], stdin.as_bytes(), 1024).await?;
            if check.code == 0 && check.bytes.is_empty() {
                return Ok(resolved);
            }
        }
    }
    Err(bad(err_msg))
}
#[derive(Deserialize)]
pub struct Page {
    #[serde(default)]
    offset: u64,
    head: Option<String>,
}
async fn run_log_page(dir: &Path, head: &str, offset: u64) -> Result<super::Output, Error> {
    let skip_arg = format!("--skip={offset}");
    run(
        dir,
        &[
            "log",
            "--no-show-signature",
            "-z",
            "--format=%H%x00%P%x00%an%x00%aI%x00%s%x00%D",
            "--max-count=51",
            &skip_arg,
            head,
            "--",
        ],
        TWO_MIB,
    )
    .await
}
async fn log_page(dir: &Path, head: &str, offset: u64) -> Result<String, Error> {
    Ok(run_log_page(dir, head, offset).await?.ok()?.text())
}
pub async fn history(
    State(app): State<Shared>,
    Route((id, slug)): Route<(String, String)>,
    Query(q): Query<Page>,
) -> Result<Json<Value>, Error> {
    let (w, tree, _) = repo_target(&app, &id, &slug).await?;
    if q.offset > 9007199254740991 {
        return Err(bad("Invalid history offset"));
    }
    let (head, branch_raw, log_text) = if let Some(h) = q.head {
        if !sha(&h) {
            return Err(bad("Invalid commit ID"));
        }
        let resolved = ensure_commit_reachable(&w.path, &tree, &h, "Invalid commit ID").await?;
        let (branch_raw, text) =
            tokio::try_join!(git(&w.path, &["branch", "--show-current"]), log_page(&w.path, &resolved, q.offset))?;
        (Some(resolved), branch_raw, Some(text))
    } else if q.offset == 0 {
        let (log_out, branch_raw) =
            tokio::try_join!(run_log_page(&w.path, "HEAD", 0), git(&w.path, &["branch", "--show-current"]))?;
        if log_out.code == 0 {
            let text = log_out.text();
            let head = match text.split('\0').next().filter(|s| sha(s)).map(str::to_owned) {
                Some(head) => Some(head),
                None => {
                    let h = run(&w.path, &["rev-parse", "--verify", "--quiet", "HEAD"], 1024).await?;
                    if h.code == 1 { None } else { Some(h.ok()?.text().trim().to_owned()) }
                }
            };
            (head, branch_raw, Some(text))
        } else {
            let h = run(&w.path, &["rev-parse", "--verify", "--quiet", "HEAD"], 1024).await?;
            if h.code == 1 {
                (None, branch_raw, None)
            } else {
                return Err(bad("Git read failed"));
            }
        }
    } else {
        let (h, branch_raw) = tokio::try_join!(
            run(&w.path, &["rev-parse", "--verify", "--quiet", "HEAD"], 1024),
            git(&w.path, &["branch", "--show-current"]),
        )?;
        let head = if h.code == 1 { None } else { Some(h.ok()?.text().trim().to_owned()) };
        let text = match &head {
            Some(head) => Some(log_page(&w.path, head, q.offset).await?),
            None => None,
        };
        (head, branch_raw, text)
    };
    let branch = Some(branch_raw.trim()).filter(|v| !v.is_empty());
    let mut commits = Vec::new();
    let mut more = false;
    if let Some(text) = &log_text {
        for fields in text.split('\0').collect::<Vec<_>>().chunks_exact(6) {
            if commits.len() == 50 {
                more = true;
                break;
            }
            commits.push(json!({"id":fields[0],"parents":fields[1].split_whitespace().collect::<Vec<_>>(),"author":fields[2],"date":fields[3],"subject":fields[4],"refs":fields[5]}));
        }
    }
    app.workspace(&id)?;
    Ok(Json(json!({"head":head,"branch":branch,"commits":commits,"hasMore":more})))
}
struct RawChange<'a> {
    old_mode: &'a str,
    new_mode: &'a str,
    old_oid: &'a str,
    new_oid: &'a str,
    status: &'a str,
    path: &'a str,
    old_path: Option<&'a str>,
}
fn raw_changes(text: &str) -> impl Iterator<Item = RawChange<'_>> {
    let mut fields = text.split_terminator('\0');
    std::iter::from_fn(move || {
        loop {
            let meta = fields.next()?;
            let Some(rest) = meta.strip_prefix(':') else {
                continue;
            };
            let mut parts = rest.split(' ');
            let (Some(old_mode), Some(new_mode), Some(old_oid), Some(new_oid), Some(status)) =
                (parts.next(), parts.next(), parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            let first = fields.next()?;
            let (path, old_path) =
                if status.starts_with(['R', 'C']) { (fields.next()?, Some(first)) } else { (first, None) };
            return Some(RawChange { old_mode, new_mode, old_oid, new_oid, status, path, old_path });
        }
    })
}
async fn read_object(dir: &Path, mode: &str, oid: &str, binary: bool) -> Result<Vec<u8>, Error> {
    if !sha(oid) {
        return Err(bad("Commit file is unavailable"));
    }
    if mode == "160000" {
        return Ok(format!("Subproject commit {oid}\n").into_bytes());
    }
    if !matches!(mode, "100644" | "100755" | "120000") {
        return Err(bad("Commit file is unavailable"));
    }
    Ok(run(dir, &["cat-file", "blob", oid], if binary { files::MAX } else { TWO_MIB }).await?.ok()?.bytes)
}
async fn file(dir: &Path, revision: &str, p: &str, binary: bool) -> Result<Vec<u8>, Error> {
    let out = git_paths(dir, &["ls-tree", "--full-tree", "-z", revision, "--", p]).await?;
    let (meta, path) = out.trim_end_matches('\0').split_once('\t').ok_or_else(|| bad("Commit file is unavailable"))?;
    let mut fields = meta.split(' ');
    let mode = fields.next().unwrap_or_default();
    let kind = fields.next().unwrap_or_default();
    let object = fields.next().filter(|p| sha(p)).ok_or_else(|| bad("Commit file is unavailable"))?;
    if path != p {
        return Err(bad("Commit file is unavailable"));
    }
    if mode == "160000" && kind == "commit" {
        return Ok(format!("Subproject commit {object}\n").into_bytes());
    }
    if kind != "blob" {
        return Err(bad("Commit file is unavailable"));
    }
    Ok(run(dir, &["cat-file", "blob", object], if binary { files::MAX } else { TWO_MIB }).await?.ok()?.bytes)
}
fn diff_tree_args<'a>(format_flags: &[&'a str], parent: Option<&'a str>, commit: &'a str) -> Vec<&'a str> {
    let mut args = vec!["diff-tree", "--root", "--no-commit-id", "-r", "-M"];
    args.extend_from_slice(format_flags);
    args.extend(["-z", "--no-ext-diff", "--no-textconv", "--no-relative"]);
    if let Some(parent) = parent {
        args.push(parent);
    }
    args.extend([commit, "--"]);
    args
}
#[derive(Deserialize)]
pub struct Details {
    path: Option<String>,
}
pub async fn commit_details(
    State(app): State<Shared>,
    Route((id, slug, commit)): Route<(String, String, String)>,
    Query(q): Query<Details>,
) -> Result<Json<Value>, Error> {
    commit_details_with_cap(app, id, slug, commit, q.path, TWO_MIB).await
}
pub(super) async fn commit_details_with_cap(
    app: Shared,
    id: String,
    slug: String,
    commit: String,
    path: Option<String>,
    raw_diff_cap: usize,
) -> Result<Json<Value>, Error> {
    if !sha(&commit) {
        return Err(bad("Invalid commit ID"));
    }
    let (w, tree, _) = repo_target(&app, &id, &slug).await?;
    let _slot = app.file_reader.acquire().await.unwrap();
    let commit = ensure_commit_reachable(&w.path, &tree, &commit, "Object is not a commit").await?;
    let text = git(
        &w.path,
        &["show", "--no-show-signature", "-s", "--format=%P%x00%B", &format!("{commit}^{{commit}}"), "--"],
    )
    .await
    .map_err(|_| bad("Object is not a commit"))?;
    let (parents, message) = text.split_once('\0').ok_or_else(|| bad("Object is not a commit"))?;
    let parent = parents.split_whitespace().next().filter(|p| sha(p));
    let response = if let Some(input) = path {
        let p = files::git_relative(&input)?;
        let image = mime(&p);
        let binary = image.is_some();
        let raw_args = diff_tree_args(&["--raw", "--full-index"], parent, &commit);
        let raw = run_prefix(&w.path, &raw_args, raw_diff_cap).await?;
        let (before, after) = if !raw.truncated {
            if raw.code != 0 {
                return Err(bad("Git read failed"));
            }
            let changed = path_text(raw.bytes)?;
            let entry = raw_changes(&changed)
                .find(|entry| entry.path == input)
                .ok_or_else(|| bad("File does not belong to this commit"))?;
            if let Some(old) = entry.old_path {
                files::git_relative(old)?;
            }
            let need_before = parent.is_some() && entry.status != "A" && entry.old_mode != "000000";
            let need_after = entry.status != "D" && entry.new_mode != "000000";
            if need_before && need_after && entry.old_mode == entry.new_mode && entry.old_oid == entry.new_oid {
                let bytes = read_object(&w.path, entry.new_mode, entry.new_oid, binary).await?;
                (Some(bytes.clone()), Some(bytes))
            } else {
                let before_fut = async {
                    if need_before {
                        Ok::<Option<Vec<u8>>, Error>(Some(
                            read_object(&w.path, entry.old_mode, entry.old_oid, binary).await?,
                        ))
                    } else {
                        Ok(None)
                    }
                };
                let after_fut = async {
                    if need_after {
                        Ok::<Option<Vec<u8>>, Error>(Some(
                            read_object(&w.path, entry.new_mode, entry.new_oid, binary).await?,
                        ))
                    } else {
                        Ok(None)
                    }
                };
                tokio::try_join!(before_fut, after_fut)?
            }
        } else {
            // Very large commits where `--raw --full-index` exceeds `raw_diff_cap` fall back to
            // compact `--name-status -z` + concurrent `ls-tree`/`cat-file` reads so file diffs
            // retain the full `--name-status` capacity.
            let ns_args = diff_tree_args(&["--name-status"], parent, &commit);
            let changed = git_paths(&w.path, &ns_args).await?;
            let (kind, _, old) = changes(&changed)
                .find(|(_, path, _)| *path == input)
                .ok_or_else(|| bad("File does not belong to this commit"))?;
            if let Some(old) = old {
                files::git_relative(old)?;
            }
            let before_fut = async {
                if let Some(parent) = parent.filter(|_| kind != "A") {
                    Ok::<Option<Vec<u8>>, Error>(Some(file(&w.path, parent, old.unwrap_or(&p), binary).await?))
                } else {
                    Ok(None)
                }
            };
            let after_fut = async {
                if kind != "D" {
                    Ok::<Option<Vec<u8>>, Error>(Some(file(&w.path, &commit, &p, binary).await?))
                } else {
                    Ok(None)
                }
            };
            tokio::try_join!(before_fut, after_fut)?
        };
        let mut out = json!({"path":p,"before":"","after":"","isBinary":false});
        super::sides(&mut out, image, before, after);
        out
    } else {
        let ns_args = diff_tree_args(&["--name-status"], parent, &commit);
        let changed = git_paths(&w.path, &ns_args).await?;
        let files = changes(&changed)
            .filter(|(_, p, _)| files::git_relative(p).is_ok())
            .map(|(s, p, old)| {
                let status = s.chars().next().map(|c| &s[..c.len_utf8()]).unwrap_or("");
                json!({"path":p,"originalPath":old,"status":status})
            })
            .collect::<Vec<_>>();
        json!({"id":commit,"parent":parent,"message":message.trim_end(),"files":files})
    };
    app.workspace(&id)?;
    Ok(Json(response))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_changes_parses_modes_oids_renames_special_paths_and_eof_truncation() {
        let old_oid = "1".repeat(40);
        let new_oid = "2".repeat(40);
        let zero = "0".repeat(40);
        let raw = format!(
            ":100644 100644 {old_oid} {new_oid} M\0a\tb.rs\0\
             :100644 120000 {old_oid} {new_oid} T\0a\nb.rs\0\
             :100644 100644 {old_oid} {new_oid} R100\0:old.rs\0:new.rs\0\
             :000000 160000 {zero} {new_oid} A\0submod\0"
        );
        let items: Vec<_> = raw_changes(&raw).collect();
        assert_eq!(items.len(), 4);
        assert_eq!((items[0].status, items[0].path, items[0].old_path), ("M", "a\tb.rs", None));
        assert_eq!((items[1].new_mode, items[1].status, items[1].path), ("120000", "T", "a\nb.rs"));
        assert_eq!((items[2].status, items[2].path, items[2].old_path), ("R100", ":new.rs", Some(":old.rs")));
        assert_eq!((items[3].new_mode, items[3].new_oid, items[3].path), ("160000", new_oid.as_str(), "submod"));

        let trunc_eof = format!(
            ":100644 100644 {old_oid} {new_oid} M\0ok.rs\0:100644 100644 {old_oid} {new_oid} R100\0orphan.rs\0"
        );
        let items_trunc: Vec<_> = raw_changes(&trunc_eof).collect();
        assert_eq!(items_trunc.len(), 1);
        assert_eq!(items_trunc[0].path, "ok.rs");
    }
}
