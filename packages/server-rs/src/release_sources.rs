//! Free release sources (github.com without the api.github.com quota): the `releases/latest`
//! redirect, status-only release-asset probes, and the `releases.atom` feed. Every miss falls
//! back silently to the API path.

use std::time::Duration;

use reqwest::{
    Client, Url,
    redirect::{Attempt, Policy},
};

pub(crate) const CONNECT_BUDGET: Duration = Duration::from_secs(5);
pub(crate) const TOTAL_BUDGET: Duration = Duration::from_secs(10);
/// Aggregate probe budget of the releases.atom walk: once the walk's cumulative elapsed
/// time exceeds it, no further entries are probed (the walk uses what it gathered or misses
/// to the API page loop). Bounds a feed of unresponsive probe routes to ~25 s of spend.
pub(crate) const WALK_PROBE_BUDGET: Duration = Duration::from_secs(25);
/// 1 MiB bound for an atom feed body.
pub(crate) const ATOM_LIMIT: usize = 1 << 20;
const MAX_REDIRECTS: usize = 5;

/// Commit time in a preview version (`X.Y.Z-dev-YYYYMMDD-HHMMSS-SHA8`). GitHub does not list a
/// withdrawn preview, so this tells which releases predate it.
pub(crate) fn preview_commit_time(version: &str) -> Option<jiff::Timestamp> {
    let mut parts = version.split_once("-dev-")?.1.split('-');
    let (day, time) = (parts.next()?, parts.next()?);
    let built = jiff::civil::DateTime::strptime("%Y%m%d%H%M%S", format!("{day}{time}")).ok()?;
    jiff::tz::Offset::UTC.to_timestamp(built).ok()
}

/// Cumulative deadline for an atom walk's probe spend: consult before an entry's probes.
/// Once expired it stays expired for the rest of the walk.
pub(crate) struct ProbeDeadline {
    start: std::time::Instant,
    budget: Duration,
}

impl ProbeDeadline {
    pub(crate) fn new(budget: Duration) -> Self {
        Self { start: std::time::Instant::now(), budget }
    }

    pub(crate) fn expired(&self) -> bool {
        self.start.elapsed() >= self.budget
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct AtomEntry {
    pub(crate) tag: String,
    pub(crate) updated: Option<String>,
}

pub(crate) struct FreeSources {
    client: Client,
    download: Url,
    allow_http: bool,
}

impl FreeSources {
    /// `download_base` is the derived github.com base: `https://github.com/` for a
    /// production https API base, or the http fixture base itself. The client carries the
    /// caller's user agent (github.com refuses UA-less requests).
    pub(crate) fn new(download_base: Url, user_agent: &str) -> Result<Self, ()> {
        let allow_http = download_base.scheme() == "http";
        let mut builder = Client::builder()
            .user_agent(user_agent.to_owned())
            .connect_timeout(CONNECT_BUDGET)
            .timeout(TOTAL_BUDGET)
            .redirect(Policy::custom(move |attempt: Attempt| {
                if attempt.previous().len() >= MAX_REDIRECTS {
                    attempt.error("too many redirects")
                } else {
                    let url = attempt.url();
                    let scheme = url.scheme();
                    if !(scheme == "https" || (allow_http && scheme == "http"))
                        || !url.username().is_empty()
                        || url.password().is_some()
                    {
                        attempt.error("unvalidated redirect target")
                    } else {
                        attempt.follow()
                    }
                }
            }));
        if allow_http {
            builder = builder.no_proxy();
        }
        let client = builder.build().map_err(|_| ())?;
        Ok(Self { client, download: download_base, allow_http })
    }

    /// `{download_base}/{repo_path}/{tail…}` request URL (`repo_path` is `owner/repo`),
    /// None when the base cannot host path segments.
    pub(crate) fn url(&self, repo_path: &str, tail: &[&str]) -> Option<Url> {
        let mut url = self.download.clone();
        url.path_segments_mut().ok()?.clear().extend(repo_path.split('/')).extend(tail.iter().copied());
        Some(url)
    }

    /// Tag from GET {download}/{repo_path}/releases/latest — None on any miss.
    pub(crate) async fn stable_redirect_tag(&self, repo_path: &str) -> Option<String> {
        self.redirect_tag(self.url(repo_path, &["releases", "latest"])?, repo_path).await
    }

    /// Tag of the release page `url` redirects to (redirects followed, final URL strictly
    /// validated) — None on any miss.
    pub(crate) async fn redirect_tag(&self, url: Url, repo_path: &str) -> Option<String> {
        let response = self.client.get(url).send().await.ok()?;
        // Status-only: the redirect's final URL is the signal; the body is never read. A miss
        // status (an error page landing) is no tag at all.
        if !response.status().is_success() {
            return None;
        }
        let final_url = response.url();
        let tag = final_url.path().strip_prefix(&format!("/{repo_path}/releases/tag/"))?;
        // Scheme https, or http only when the download base is http; host and port must equal
        // the download base's. Query and fragment are ignored. Percent-escaped tags are refused:
        // rune tags never need escaping and an escaped tag would not round-trip into the offer.
        let scheme = final_url.scheme();
        let valid = (scheme == "https" || (self.allow_http && scheme == "http"))
            && final_url.host() == self.download.host()
            && final_url.port() == self.download.port()
            && !tag.is_empty()
            && !tag.contains(['/', '%']);
        valid.then(|| tag.to_owned())
    }

    /// Status-only GET {download}/{repo_path}/releases/download/{tag}/{asset} — true only on 2xx.
    pub(crate) async fn asset_exists(&self, repo_path: &str, tag: &str, asset: &str) -> bool {
        self.probe_asset(repo_path, tag, asset).await.is_some()
    }

    /// Status-only GET {download}/{repo_path}/releases/download/{tag}/{asset} — `None` unless 2xx,
    /// otherwise `Some(parsed Last-Modified)`.
    pub(crate) async fn probe_asset(&self, repo_path: &str, tag: &str, asset: &str) -> Option<Option<jiff::Timestamp>> {
        let url = self.url(repo_path, &["releases", "download", tag, asset])?;
        self.probe_url_last_modified(&url).await
    }

    /// Status-only GET of an externally built URL (e.g. a release asset URL the caller
    /// percent-encoded per segment) — 2xx = true; the body is dropped unread.
    pub(crate) async fn probe_url(&self, url: &Url) -> bool {
        self.probe_url_last_modified(url).await.is_some()
    }

    /// Status-only GET of an externally built URL — `None` unless 2xx, otherwise
    /// `Some(parsed Last-Modified)`.
    pub(crate) async fn probe_url_last_modified(&self, url: &Url) -> Option<Option<jiff::Timestamp>> {
        let response = self.client.get(url.clone()).send().await.ok()?;
        if !response.status().is_success() {
            return None;
        }
        let modified = response
            .headers()
            .get(reqwest::header::LAST_MODIFIED)
            .and_then(|value| value.to_str().ok())
            .and_then(|raw| jiff::fmt::rfc2822::DateTimeParser::new().parse_timestamp(raw.trim()).ok());
        Some(modified)
    }

    /// Entries of GET {download}/{repo_path}/releases.atom — None on any transport, non-2xx,
    /// oversize, or parse miss.
    pub(crate) async fn atom_feed(&self, repo_path: &str) -> Option<Vec<AtomEntry>> {
        let url = self.url(repo_path, &["releases.atom"])?;
        let mut response = self.client.get(url).send().await.ok()?;
        if !response.status().is_success() {
            return None;
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.ok()? {
            if body.len() + chunk.len() > ATOM_LIMIT {
                return None;
            }
            body.extend_from_slice(&chunk);
        }
        parse_atom(&body)
    }
}

/// Hand-rolled, fail-closed parser: None when the bytes are not a feed; Some(entries)
/// (possibly empty) otherwise, ordered newest-first by parsed `<updated>` timestamp
/// (GitHub's `releases.atom` is not guaranteed to be sorted by publication time), with
/// missing or unparseable timestamps last and document order preserved on ties.
pub(crate) fn parse_atom(bytes: &[u8]) -> Option<Vec<AtomEntry>> {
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
        entries.push(AtomEntry { tag, updated: element_text(block, "updated") });
    }
    entries.sort_by(|a, b| {
        let ts = |e: &AtomEntry| e.updated.as_deref().and_then(|raw| raw.trim().parse::<jiff::Timestamp>().ok());
        ts(b).cmp(&ts(a))
    });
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
            Some(next) if next == '>' || next.is_ascii_whitespace() => return Some(scanned + start),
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
        let Some((key, value)) = attr.split_once('=') else { continue };
        if key != name {
            continue;
        }
        let Some(quote) = value.chars().next() else { continue };
        if quote != '"' && quote != '\'' {
            continue;
        }
        let end = value[1..].find(quote)?;
        return Some(&value[1..1 + end]);
    }
    None
}

/// Unescaped inner text of the first `<name…>…</name>` element in `block`.
fn element_text(block: &str, name: &str) -> Option<String> {
    let open = format!("<{name}");
    let start = block.find(&open)?;
    let after = &block[start + open.len()..];
    let inner = &after[after.find('>')? + 1..];
    let end = inner.find(&format!("</{name}>"))?;
    Some(unescape(&inner[..end]))
}

/// Unescapes the five named XML entities and decimal/hex numeric references; any other `&`
/// sequence passes through untouched.
fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(index) = rest.find('&') {
        out.push_str(&rest[..index]);
        rest = &rest[index..];
        let decoded = rest
            .strip_prefix("&amp;")
            .map(|tail| ('&', tail))
            .or_else(|| rest.strip_prefix("&lt;").map(|tail| ('<', tail)))
            .or_else(|| rest.strip_prefix("&gt;").map(|tail| ('>', tail)))
            .or_else(|| rest.strip_prefix("&quot;").map(|tail| ('"', tail)))
            .or_else(|| rest.strip_prefix("&apos;").map(|tail| ('\'', tail)))
            .or_else(|| numeric_ref(rest));
        match decoded {
            Some((ch, tail)) => {
                out.push(ch);
                rest = tail;
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// `&#NNNN;` (decimal) or `&#xHHHH;` (hex) → (char, remaining text).
fn numeric_ref(entity: &str) -> Option<(char, &str)> {
    let body = entity.strip_prefix("&#")?;
    let (digits, tail) = body.split_once(';')?;
    if digits.is_empty() || digits.len() > 8 {
        return None;
    }
    let code = if let Some(hex) = digits.strip_prefix(['x', 'X']) {
        u32::from_str_radix(hex, 16).ok()?
    } else {
        digits.parse::<u32>().ok()?
    };
    Some((char::from_u32(code)?, tail))
}

#[cfg(test)]
mod tests {
    use super::parse_atom;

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
        assert_eq!(tags, vec!["v2.0.1-dev-20261219-054144-03657331", "v2.0.1", "v2.0.0"]);
    }
}
