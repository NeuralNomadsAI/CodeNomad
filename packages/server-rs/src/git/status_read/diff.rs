//! Single-file staged or unstaged diff reader and image MIME classification.
use super::super::{
    TWO_MIB, bad, config_guard,
    preview::{Side, read_object, render_sides},
    repo, run,
};
use super::{
    batch, diff_args,
    parse::{Counts, RawOrStat, parse_raw_and_stats, simple},
};
use crate::{Error, Shared, fs_util};
use axum::{
    Json,
    extract::{Path as Route, Query, State},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

async fn new_file(dir: &Path, filter_flags: &[String], p: &str) -> Result<Counts, Error> {
    let full = dir.join(p);
    let full = full.to_str().ok_or_else(|| bad("Invalid path"))?;
    let output =
        run(dir, &diff_args(filter_flags, &["--numstat"], &["--no-index", "--", "/dev/null", full]), 4096).await?;
    if !matches!(output.code, 0 | 1) {
        return Err(bad("Unable to read untracked file"));
    }
    Ok(simple(&output.text()).unwrap_or_default())
}

pub fn mime(p: &str) -> Option<&'static str> {
    let ext = p.rsplit('.').next()?;
    if ext.eq_ignore_ascii_case("png") {
        Some("image/png")
    } else if ext.eq_ignore_ascii_case("jpg") || ext.eq_ignore_ascii_case("jpeg") {
        Some("image/jpeg")
    } else if ext.eq_ignore_ascii_case("gif") {
        Some("image/gif")
    } else if ext.eq_ignore_ascii_case("webp") {
        Some("image/webp")
    } else if ext.eq_ignore_ascii_case("avif") {
        Some("image/avif")
    } else if ext.eq_ignore_ascii_case("bmp") {
        Some("image/bmp")
    } else if ext.eq_ignore_ascii_case("ico") {
        Some("image/x-icon")
    } else if ext.eq_ignore_ascii_case("svg") {
        Some("image/svg+xml")
    } else {
        None
    }
}

async fn blob(dir: &Path, revision: &str, max: usize) -> Result<Option<Side>, Error> {
    let result = run(dir, &["cat-file", "blob", revision], max).await?;
    Ok((result.code == 0).then_some(Side { bytes: result.bytes, special: false }))
}

async fn working_tree_side(dir: PathBuf, path: String, max: usize) -> Result<Option<Vec<u8>>, Error> {
    tokio::task::spawn_blocking(move || {
        let candidate = crate::fs_util::links::target(&dir, &path);
        if let Ok(target) = std::fs::read_link(candidate) {
            let bytes = target.as_os_str().as_encoded_bytes();
            if bytes.len() > max {
                return Err(bad("Selected file is too large to attach"));
            }
            return Ok(Some(bytes.to_vec()));
        }
        crate::fs_util::links::read_lenient(&dir, &path, max)
    })
    .await
    .map_err(|_| bad("Selected path is unavailable"))?
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffQuery {
    path: String,
    original_path: Option<String>,
    scope: String,
}

pub async fn diff(
    State(app): State<Shared>,
    Route((id, slug)): Route<(String, String)>,
    Query(q): Query<DiffQuery>,
) -> Result<Json<Value>, Error> {
    let w = repo(&app, &id, &slug).await?;
    let p = fs_util::git_relative(&q.path)?;
    let old = q.original_path.as_deref().filter(|p| !p.is_empty()).map(fs_util::git_relative).transpose()?;
    let stage = match q.scope.as_str() {
        "staged" => true,
        "unstaged" => false,
        _ => return Err(bad("Invalid diff scope")),
    };
    let _slot = app.file_reader.acquire().await.unwrap();
    let (w_guard, p_guard, old_guard) = (w.clone(), p.clone(), old.clone());
    let (working_link, filter_lookup) = tokio::task::spawn_blocking(move || -> Result<_, Error> {
        fs_util::root(&w_guard)?;
        crate::fs_util::links::guard(&w_guard.path, &p_guard)?;
        if let Some(old) = &old_guard {
            crate::fs_util::links::guard(&w_guard.path, old)?;
        }
        let link = !stage
            && std::fs::symlink_metadata(w_guard.path.join(p_guard)).is_ok_and(|meta| meta.file_type().is_symlink());
        Ok((link, config_guard::lookup_or_prepare(&w_guard.path)))
    })
    .await
    .map_err(|_| bad("Selected path is unavailable"))??;
    let filter_flags = config_guard::finish_lookup(&w.path, filter_lookup).await?;
    let mut args = diff_args(
        &filter_flags,
        &["--raw", "--no-abbrev", "--numstat", "-z", "--relative", "--find-renames", "--find-copies"],
        &[],
    );
    if stage {
        args.push("--cached");
    }
    args.extend(["--", &p]);
    if let Some(old) = &old
        && old != &p
    {
        args.push(old);
    }
    // Both pathspecs are needed for rename detection. A copy's source can also
    // have a separate change, so match the destination in both sections.
    let (metadata, batch) = batch::metadata(&w.path, &args, old.is_none() && !working_link).await?;
    let mut change = None;
    let mut binary = None;
    parse_raw_and_stats(&metadata, |item| match item {
        RawOrStat::Raw(raw) if raw.path == p && raw.status != "U" => change = Some(raw),
        RawOrStat::Stat { path, counts, .. } if path == p => binary = Some(counts.2),
        _ => {}
    });
    // Drop an unused reader before any further command can queue for a Git slot.
    let batch = batch.filter(|_| binary.is_some() && change.as_ref().is_some_and(batch::regular));
    if binary.is_none() && !stage && !working_link {
        let target_path = crate::fs_util::links::target(&w.path, &p);
        let is_file = tokio::task::spawn_blocking(move || target_path.is_file()).await.unwrap_or(false);
        if is_file {
            binary = Some(new_file(&w.path, &filter_flags, &p).await?.2);
        }
    }
    let mut output = json!({"path":p,"originalPath":old,"scope":q.scope,"before":"","after":"","isBinary":false});
    let image = mime(&p);
    let regular_bound = if image.is_some() { fs_util::MAX } else { TWO_MIB };
    if !working_link && image.is_none() && binary == Some(true) {
        output["isBinary"] = json!(true);
        app.workspace(&id)?;
        return Ok(Json(output));
    }
    let (before, after) = if stage {
        if let Some(raw) = &change {
            if let Some(batch) = batch {
                batch.read(raw, true, regular_bound).await?
            } else {
                raw.pair(&w.path, image.is_some()).await?
            }
        } else {
            let head = format!("HEAD:./{p}");
            let index = format!(":./{p}");
            tokio::try_join!(blob(&w.path, &head, regular_bound), blob(&w.path, &index, regular_bound))?
        }
    } else {
        let before = async {
            if let Some(raw) = &change {
                if let Some(batch) = batch {
                    Ok(batch.read(raw, false, regular_bound).await?.0)
                } else {
                    raw.before(&w.path, image.is_some()).await
                }
            } else {
                blob(&w.path, &format!(":./{p}"), regular_bound).await
            }
        };
        let mode = change.as_ref().map(|raw| raw.new_mode);
        let after = async {
            if mode == Some("160000") {
                // Unstaged raw diffs report zero for the new OID. Pin discovery to
                // this submodule so a missing .git cannot resolve the parent's HEAD.
                let args = ["--git-dir=.git", "rev-parse", "--verify", "HEAD"];
                let head = run(&w.path.join(&p), &args, 1024).await?.ok()?.text();
                return read_object(&w.path, "160000", head.trim(), false).await.map(Some);
            }
            let special = working_link || mode == Some("120000");
            let max = if special { TWO_MIB } else { regular_bound };
            Ok(working_tree_side(w.path.clone(), p.clone(), max).await?.map(|bytes| Side { bytes, special }))
        };
        tokio::try_join!(before, after)?
    };
    let output = render_sides(output, image, before, after).await?;
    app.workspace(&id)?;
    Ok(Json(output))
}
