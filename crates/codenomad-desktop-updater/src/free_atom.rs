//! The `releases.atom` half of API-free discovery: the byte-bounded feed fetch, the
//! hand-rolled fail-closed parser, and the `GithubRelease`-shaped record an entry
//! synthesizes for the shared selection tail.

use semver::Version;
use url::Url;

use super::{
    GithubRelease, RUNE_MANIFEST_FILENAME, free::tag_version, manifest::is_valid_utc_timestamp,
};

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

/// Valid UTC `<updated>` timestamp for a parsed `releases.atom` entry.
pub(crate) fn valid_updated(entry: &AtomEntry) -> Option<&str> {
    entry
        .updated
        .as_deref()
        .map(str::trim)
        .filter(|v| is_valid_utc_timestamp(v))
}

/// Hand-rolled, fail-closed parser: None when the bytes are not a feed; Some(entries)
/// (possibly empty) otherwise, ordered newest-first by valid UTC `<updated>` timestamp
/// (GitHub's `releases.atom` is not guaranteed to be sorted by publication time), with
/// missing or unparseable timestamps last and document order preserved on ties.
fn parse_atom(bytes: &[u8]) -> Option<Vec<AtomEntry>> {
    let text = std::str::from_utf8(bytes).ok()?;
    if !text.contains("<feed") {
        return None;
    }
    let mut entries = Vec::new();
    let mut rest = text;
    while let Some(start) = find_entry_open(rest) {
        let open_end = rest[start..].find('>')? + start + 1;
        let block_end = rest[open_end..].find("</entry>")? + open_end;
        let block = &rest[open_end..block_end];
        rest = &rest[block_end + "</entry>".len()..];
        // Entries without a usable tag link are skipped.
        let Some(tag) = link_tag(block) else { continue };
        entries.push(AtomEntry {
            tag,
            updated: element_text(block, "updated"),
        });
    }
    entries.sort_by(|a, b| valid_updated(b).cmp(&valid_updated(a)));
    Some(entries)
}

/// Offset of the next `<entry>` opening element, tolerating attributes and whitespace in
/// the tag (`<entry>`, `<entry >`, `<entry xml:base="…">`); `<entry` followed by any other
/// character opens a differently named element and is never an entry. None when no entry
/// opens.
fn find_entry_open(text: &str) -> Option<usize> {
    let mut scanned = 0;
    let mut rest = text;
    while let Some(start) = rest.find("<entry") {
        let after = &rest[start + "<entry".len()..];
        match after.chars().next() {
            Some(next) if next == '>' || next.is_ascii_whitespace() => {
                return Some(scanned + start);
            }
            _ => {}
        }
        scanned += start + "<entry".len();
        rest = after;
    }
    None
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

#[cfg(test)]
mod tests {
    use super::parse_atom;

    #[test]
    fn parse_atom_tolerates_attributes_and_whitespace_in_entry_openings() {
        let feed = concat!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>",
            "<feed xmlns=\"http://www.w3.org/2005/Atom\">",
            "<entry xml:base=\"https://github.com/NeuralNomadsAI/CodeNomad/\">",
            "<updated>2026-12-17T09:00:00Z</updated>",
            "<link rel=\"alternate\" href=\"https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.3.0-dev-20261217-aaaaaaaa\"/>",
            "</entry>",
            "<entry >",
            "<updated>2026-12-10T09:00:00Z</updated>",
            "<link rel=\"alternate\" href=\"https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.2.9\"/>",
            "</entry>",
            "<entryignored>decoy</entryignored></feed>",
        );
        // `<entry …>` with attributes and `<entry >` with whitespace both open real entries
        // (GitHub's own feed emits plain `<entry>`, but atom permits attributes); an element
        // whose name merely starts with "entry" is not one.
        let entries = parse_atom(feed.as_bytes()).expect("attribute-carrying entries parse");
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].tag, "v1.3.0-dev-20261217-aaaaaaaa");
        assert_eq!(entries[0].updated.as_deref(), Some("2026-12-17T09:00:00Z"));
        assert_eq!(entries[1].tag, "v1.2.9");
        assert_eq!(entries[1].updated.as_deref(), Some("2026-12-10T09:00:00Z"));
    }

    #[test]
    fn parse_atom_orders_entries_by_updated_timestamp_newest_first() {
        let feed = concat!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>",
            "<feed xmlns=\"http://www.w3.org/2005/Atom\">",
            "<entry><updated>not-a-timestamp</updated>",
            "<link rel=\"alternate\" href=\"https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v2.0.0\"/></entry>",
            "<entry><updated>2026-12-19T02:19:01Z</updated>",
            "<link rel=\"alternate\" href=\"https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v2.0.1\"/></entry>",
            "<entry><updated>2026-12-19T07:36:45Z</updated>",
            "<link rel=\"alternate\" href=\"https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v2.0.1-dev-20261219-054144-03657331\"/></entry>",
            "</feed>",
        );
        let entries = parse_atom(feed.as_bytes()).expect("feed parses");
        let tags: Vec<&str> = entries.iter().map(|e| e.tag.as_str()).collect();
        assert_eq!(
            tags,
            vec!["v2.0.1-dev-20261219-054144-03657331", "v2.0.1", "v2.0.0"]
        );
    }
}
