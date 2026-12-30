//! A Git diff identifies each side by mode and object, including non-file entries.
use super::{TWO_MIB, bad, run, sha};
use crate::{Error, fs_util};
use serde_json::{Value, json};
use std::path::Path;

pub(super) struct RawChange<'a> {
    pub old_mode: &'a str,
    pub new_mode: &'a str,
    pub old_oid: &'a str,
    pub new_oid: &'a str,
    pub status: &'a str,
    pub path: &'a str,
    pub old_path: Option<&'a str>,
}

impl<'a> RawChange<'a> {
    pub fn parse(head: &'a str, fields: &mut impl Iterator<Item = &'a str>) -> Option<Self> {
        let mut parts = head.strip_prefix(':')?.split(' ');
        let old_mode = parts.next()?;
        let new_mode = parts.next()?;
        let old_oid = parts.next()?;
        let new_oid = parts.next()?;
        let status = parts.next()?;
        let first = fields.next()?;
        let (path, old_path) =
            if status.starts_with(['R', 'C']) { (fields.next()?, Some(first)) } else { (first, None) };
        Some(Self { old_mode, new_mode, old_oid, new_oid, status, path, old_path })
    }

    pub async fn before(&self, dir: &Path, image: bool) -> Result<Option<Side>, Error> {
        if self.old_mode == "000000" {
            return Ok(None);
        }
        read_object(dir, self.old_mode, self.old_oid, image).await.map(Some)
    }

    pub async fn pair(&self, dir: &Path, image: bool) -> Result<(Option<Side>, Option<Side>), Error> {
        if self.old_mode == self.new_mode && self.old_oid == self.new_oid {
            let side = self.before(dir, image).await?;
            return Ok((side.clone(), side));
        }
        let after = async {
            if self.new_mode == "000000" {
                return Ok(None);
            }
            read_object(dir, self.new_mode, self.new_oid, image).await.map(Some)
        };
        tokio::try_join!(self.before(dir, image), after)
    }
}

#[derive(Clone)]
pub(super) struct Side {
    pub bytes: Vec<u8>,
    pub special: bool,
}

pub(super) async fn read_object(dir: &Path, mode: &str, oid: &str, image: bool) -> Result<Side, Error> {
    if !sha(oid) {
        return Err(bad("Commit file is unavailable"));
    }
    if mode == "160000" {
        return Ok(Side { bytes: format!("Subproject commit {oid}\n").into_bytes(), special: true });
    }
    if !matches!(mode, "100644" | "100755" | "120000") {
        return Err(bad("Commit file is unavailable"));
    }
    let special = mode == "120000";
    let max = if image && !special { fs_util::MAX } else { TWO_MIB };
    let bytes = run(dir, &["cat-file", "blob", oid], max).await?.ok()?.bytes;
    Ok(Side { bytes, special })
}

const INLINE_SIDES_MAX_BYTES: usize = 64 * 1024;

pub(super) async fn render_sides(
    mut out: Value,
    image: Option<&'static str>,
    before: Option<Side>,
    after: Option<Side>,
) -> Result<Value, Error> {
    let total = before.as_ref().map_or(0, |s| s.bytes.len()) + after.as_ref().map_or(0, |s| s.bytes.len());
    if image.is_none() && total <= INLINE_SIDES_MAX_BYTES {
        sides(&mut out, image, before, after);
        return Ok(out);
    }
    tokio::task::spawn_blocking(move || {
        sides(&mut out, image, before, after);
        out
    })
    .await
    .map_err(|_| bad("Selected path is unavailable"))
}

fn into_lossy_string(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap_or_else(|err| String::from_utf8_lossy(err.as_bytes()).into_owned())
}

pub(super) fn sides(out: &mut Value, image: Option<&str>, before: Option<Side>, after: Option<Side>) {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let special = before.iter().chain(&after).any(|s| s.special);
    if let Some(mime) = image.filter(|_| !special) {
        let encode = |side: Side| STANDARD.encode(side.bytes);
        out["isBinary"] = json!(true);
        out["image"] = json!({"mime": mime, "before": before.map(encode), "after": after.map(encode)});
        return;
    }
    // Keep a link target or submodule revision visible opposite a binary file.
    let text = |side: Side| {
        (!special
            || side.special
            || memchr::memchr(0, &side.bytes).is_none() && std::str::from_utf8(&side.bytes).is_ok())
        .then_some(side.bytes)
    };
    let before = before.and_then(text).unwrap_or_default();
    let after = after.and_then(text).unwrap_or_default();
    if memchr::memchr(0, &before).is_some() || memchr::memchr(0, &after).is_some() {
        out["isBinary"] = json!(true);
    } else {
        out["before"] = Value::String(into_lossy_string(before));
        out["after"] = Value::String(into_lossy_string(after));
    }
}
