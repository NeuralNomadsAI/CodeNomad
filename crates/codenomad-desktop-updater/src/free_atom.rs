//! The `releases.atom` half of API-free discovery: the byte-bounded feed fetch, the
//! hand-rolled fail-closed parser, and the `GithubRelease`-shaped record an entry
//! synthesizes for the shared selection tail.

use semver::Version;
use url::Url;

use super::{GithubRelease, RUNE_MANIFEST_FILENAME, free::tag_version};

/// Maximum accepted `releases.atom` byte count.
const MAX_ATOM_BYTES: usize = 1024 * 1024;

/// One `releases.atom` feed entry: the release tag from the entry link and its optional
/// update timestamp. The updater's offers carry `PreviewOrdering` timestamps only, so the
/// release notes are not parsed.
pub(crate) struct AtomEntry {
    pub(crate) tag: String,
    pub(crate) updated: Option<String>,
}

/// Fetches and parses `releases.atom` (1 MiB bound). Any transport, status, size, or parse
/// miss is None and the caller falls back to the API path.
pub(crate) async fn fetch_atom(client: &reqwest::Client, url: Url) -> Option<Vec<AtomEntry>> {
    let mut response = client.get(url).send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        let next_len = body.len().saturating_add(chunk.len());
        if next_len > MAX_ATOM_BYTES {
            return None;
        }
        body.extend_from_slice(&chunk);
    }
    parse_atom(&body)
}

/// Hand-rolled, fail-closed parser: None when the bytes are not a feed; Some(entries)
/// (possibly empty) otherwise, preserving document order (newest-first).
fn parse_atom(bytes: &[u8]) -> Option<Vec<AtomEntry>> {
    let text = std::str::from_utf8(bytes).ok()?;
    if !text.contains("<feed") {
        return None;
    }
    let mut entries = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("<entry>") {
        let block_end = rest[start..].find("</entry>")? + start;
        let block = &rest[start + "<entry>".len()..block_end];
        rest = &rest[block_end + "</entry>".len()..];
        // Entries without a usable tag link are skipped.
        let Some(tag) = link_tag(block) else { continue };
        entries.push(AtomEntry {
            tag,
            updated: element_text(block, "updated"),
        });
    }
    Some(entries)
}

/// Tag from the entry's first `<link … href="…">` containing `/releases/tag/`: the path suffix
/// after the last `/releases/tag/`, trimmed of a trailing `/`.
fn link_tag(block: &str) -> Option<String> {
    let mut rest = block;
    while let Some(start) = rest.find("<link") {
        let after = &rest[start + "<link".len()..];
        let Some(close) = after.find('>') else { break };
        let element = &after[..close];
        rest = &after[close + 1..];
        if let Some(href) = attr_value(element, "href")
            && let Some((_, tag)) = href.rsplit_once("/releases/tag/")
        {
            let tag = tag.trim_end_matches('/');
            if !tag.is_empty() {
                return Some(tag.to_owned());
            }
        }
    }
    None
}

/// Value of a double- or single-quoted `name="…"` attribute in an element's attribute text.
fn attr_value<'a>(element: &'a str, name: &str) -> Option<&'a str> {
    for attr in element.split_ascii_whitespace() {
        let Some((key, value)) = attr.split_once('=') else {
            continue;
        };
        if key != name {
            continue;
        }
        let Some(quote) = value.chars().next() else {
            continue;
        };
        if quote != '"' && quote != '\'' {
            continue;
        }
        let end = value[1..].find(quote)?;
        return Some(&value[1..1 + end]);
    }
    None
}

/// Inner text of the first `<name…>…</name>` element in `block`.
fn element_text(block: &str, name: &str) -> Option<String> {
    let open = format!("<{name}");
    let start = block.find(&open)?;
    let after = &block[start + open.len()..];
    let inner = &after[after.find('>')? + 1..];
    let end = inner.find(&format!("</{name}>"))?;
    Some(inner[..end].to_string())
}

/// Synthesizes the `GithubRelease`-shaped record for an atom entry: the release carries the
/// manifest asset only where the caller probed it, and `prerelease` follows the tag shape
/// (a version without a pre-release component is a stable-shaped tag).
pub(crate) fn atom_release(entry: &AtomEntry) -> Option<GithubRelease> {
    let version = tag_version(&entry.tag)?;
    let prerelease = Version::parse(&version)
        .map(|semver| !semver.pre.is_empty())
        .unwrap_or(true);
    Some(GithubRelease {
        tag_name: entry.tag.clone(),
        draft: false,
        prerelease,
        published_at: entry.updated.clone(),
        asset_names: vec![RUNE_MANIFEST_FILENAME.to_string()],
    })
}
