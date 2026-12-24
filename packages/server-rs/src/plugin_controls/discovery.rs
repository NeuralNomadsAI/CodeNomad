//! Discovery loader proofs (`opencode/plugin-discovery-loaders.ts`).

use std::{
    collections::BTreeSet,
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use crate::bench::checked_fixture_path as confined;
use crate::fs_util::node_path::Style;

pub(super) const DISCOVERY_MAX_CHILDREN: usize = 256;

const ENTRYPOINT_EXTENSIONS: &[&str] = &[".ts", ".tsx", ".js", ".jsx", ".mts", ".mjs", ".cts", ".cjs"];

/// `escapes` (`plugin-discovery-loaders.ts:25`): whether a `relative` path leaves its base.
pub(super) fn escapes(style: Style, relative: &str) -> bool {
    let sep = if style == Style::Win32 { "\\" } else { "/" };
    relative == ".."
        || relative.starts_with(&format!("..{sep}"))
        || relative.starts_with("../")
        || style.is_absolute(relative)
}

fn extname(name: &str) -> &str {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    match base.rfind('.') {
        Some(idx) if idx > 0 => &base[idx..],
        _ => "",
    }
}

/// `discoveryEntrypointShape` (`plugin-discovery-loaders.ts:16`).
pub(super) fn discovery_entrypoint_shape(style: Style, child: &str, file: &str) -> bool {
    let relative = style.relative(child, file);
    if relative.is_empty() {
        return child.ends_with(".ts") || child.ends_with(".js");
    }
    if escapes(style, &relative) || relative.contains('/') || relative.contains('\\') {
        return false;
    }
    let ext = extname(&relative);
    if !ENTRYPOINT_EXTENSIONS.contains(&ext) {
        return false;
    }
    let stem = &relative[..relative.len() - ext.len()];
    matches!(stem, "server" | "index")
}

/// Three-valued selection: `Some(Some(path))` = exact selected entrypoint,
/// `Some(None)` = provably skipped / empty, `None` = uncertain.
pub(super) fn selected_entrypoint(directory: &Path) -> Option<Option<PathBuf>> {
    let entries: Vec<fs::DirEntry> =
        fs::read_dir(confined(directory).ok()?).ok()?.collect::<Result<Vec<_>, _>>().ok()?;
    if entries.len() > DISCOVERY_MAX_CHILDREN {
        return None;
    }
    let style = Style::host();
    for base in ["server", "index"] {
        let prefix = format!("{base}.");
        let found: Vec<String> = entries
            .iter()
            .filter_map(|e| {
                let name = e.file_name().to_str()?.to_owned();
                let lower = name.to_ascii_lowercase();
                (lower == base || lower.starts_with(&prefix)).then_some(name)
            })
            .collect();
        if found.is_empty() {
            continue;
        }
        if found.len() > 1 {
            return None;
        }
        let only = &found[0];
        let ext = extname(only);
        if only != &format!("{base}{ext}") || !ENTRYPOINT_EXTENSIONS.contains(&ext) {
            return None;
        }
        let file = directory.join(only);
        confined(&file).ok()?;
        let meta = fs::metadata(&file).ok()?;
        if !meta.is_file() {
            return None;
        }
        let root = crate::fs_util::paths::canonicalize(directory).ok()?;
        let server = crate::fs_util::paths::canonicalize(&file).ok()?;
        let rel = style.relative(&root.to_string_lossy(), &server.to_string_lossy());
        if escapes(style, &rel) {
            return None;
        }
        return Some(Some(file));
    }
    Some(None)
}

/// `discoveryEntrypointOf` (`plugin-discovery-loaders.ts:35`).
pub(super) fn discovery_entrypoint_of(child: &Path) -> Option<Option<PathBuf>> {
    confined(child).ok()?;
    let meta = match fs::metadata(child) {
        Ok(m) => m,
        Err(e) if e.kind() == ErrorKind::NotFound => return Some(None),
        Err(_) => return None,
    };
    if meta.is_file() {
        let name = child.file_name().and_then(|n| n.to_str()).unwrap_or("");
        return if name.ends_with(".ts") || name.ends_with(".js") {
            Some(Some(child.to_path_buf()))
        } else {
            Some(None)
        };
    }
    if !meta.is_dir() {
        return Some(None);
    }
    selected_entrypoint(child)
}

/// `declaredEntrypointOf` (`plugin-discovery-loaders.ts:54`).
pub(super) fn declared_entrypoint_of(target: &Path) -> Option<Option<PathBuf>> {
    confined(target).ok()?;
    let meta = match fs::metadata(target) {
        Ok(m) => m,
        Err(e) if e.kind() == ErrorKind::NotFound => return Some(None),
        Err(_) => return None,
    };
    if meta.is_dir() { selected_entrypoint(target) } else { Some(None) }
}

pub(super) struct ResolvedInventoryItem {
    pub(super) id: String,
    pub(super) service: String,
    pub(super) path: PathBuf,
    pub(super) real: PathBuf,
}

pub(super) fn resolve_inventory_item(id: String, service: String) -> Option<ResolvedInventoryItem> {
    let path = PathBuf::from(&service);
    confined(&path).ok()?;
    let real = crate::fs_util::paths::canonicalize(&path).unwrap_or_else(|_| path.clone());
    Some(ResolvedInventoryItem { id, service, path, real })
}

/// `reportingEntries` (`plugin-discovery-loaders.ts:144`).
pub(super) fn reporting_entries<'a>(
    entrypoint: &Path,
    inventory: &'a [ResolvedInventoryItem],
) -> Vec<&'a ResolvedInventoryItem> {
    if confined(entrypoint).is_err() {
        return Vec::new();
    }
    let real = crate::fs_util::paths::canonicalize(entrypoint).unwrap_or_else(|_| entrypoint.to_path_buf());
    inventory.iter().filter(|entry| entry.path == entrypoint || entry.real == real).collect()
}

/// `discoveryLoaders` (`plugin-discovery-loaders.ts:106`) on the host filesystem.
pub(super) fn discovery_loaders(folders: &[String], inventory: &[ResolvedInventoryItem]) -> Option<Vec<Vec<String>>> {
    let mut loaders = Vec::new();
    for folder in folders {
        let host_folder = Path::new(folder);
        confined(host_folder).ok()?;
        let children = match fs::read_dir(host_folder) {
            Ok(rd) => rd.collect::<Result<Vec<_>, _>>().ok()?,
            Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => continue,
            Err(_) => return None,
        };
        if children.len() > DISCOVERY_MAX_CHILDREN {
            return None;
        }
        for child in children {
            let Some(name) = child.file_name().to_str().map(str::to_owned) else {
                loaders.push(Vec::new());
                continue;
            };
            let entrypoint = match discovery_entrypoint_of(&host_folder.join(&name)) {
                Some(None) => continue,
                None => {
                    loaders.push(Vec::new());
                    continue;
                }
                Some(Some(ep)) => ep,
            };
            let mut ids = BTreeSet::new();
            for entry in reporting_entries(&entrypoint, inventory) {
                ids.insert(entry.id.clone());
            }
            loaders.push(ids.into_iter().collect());
        }
    }
    Some(loaders)
}

/// Strictly validates and decodes percent-escapes as Node `decodeURIComponent` / `fileURLToPath` does
/// (rejecting malformed `%` sequences such as `%zz` or truncated `%2`, as well as invalid UTF-8).
fn strict_percent_decode(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hex = |b: u8| match b {
                b'0'..=b'9' => Some(b - b'0'),
                b'a'..=b'f' => Some(b - b'a' + 10),
                b'A'..=b'F' => Some(b - b'A' + 10),
                _ => None,
            };
            let hi = hex(bytes[i + 1])?;
            let lo = hex(bytes[i + 2])?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Converts a `file://` URL to a local path using Node `fileURLToPath` semantics.
pub(super) fn file_url_to_path(raw: &str, style: Style) -> Option<String> {
    let url = reqwest::Url::parse(raw).ok()?;
    if url.scheme() != "file" || url.query().is_some() || url.fragment().is_some() {
        return None;
    }
    // Node `fileURLToPath` rejects percent-encoded path separators (`%2f`/`%2F`, and `%5c`/`%5C` on Windows)
    // and malformed `%` escapes (e.g. `%zz`).
    let raw_path = url.path();
    let lower_path = raw_path.to_ascii_lowercase();
    if lower_path.contains("%2f") || (style == Style::Win32 && lower_path.contains("%5c")) {
        return None;
    }
    let decoded = strict_percent_decode(raw_path)?;
    if decoded.contains('\0') {
        return None;
    }
    if style == Style::Posix {
        if url.host_str().is_some_and(|h| !h.is_empty() && !h.eq_ignore_ascii_case("localhost")) {
            return None;
        }
        return Some(decoded);
    }
    let path = url.to_file_path().ok()?;
    Some(path.to_string_lossy().into_owned())
}
