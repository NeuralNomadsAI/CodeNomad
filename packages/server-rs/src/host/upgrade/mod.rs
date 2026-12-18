//! Standalone `codenomad-rs --upgrade` / `codenomad-rs upgrade` self-updater.
//!
//! Reads `latest-rune.json` (and `latest-rune.json.sig`) from GitHub Releases, verifies the
//! minisign Ed25519 signature and SHA-256 digest of the host's `*-server` archive against the
//! build-pinned `TAURI_UPDATER_PUBKEY`, and atomically replaces `codenomad-rs`, `public/`, and
//! `plugins/` with automatic rollback on failure.
mod api;
mod archive;
mod free;
#[cfg(test)]
mod free_tests;
mod minisign;
#[cfg(test)]
mod tests;
pub(crate) use api::{capability, restart_requested, restart_supported, routes};

use std::{
    env, fs,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use reqwest::Client;
use semver::Version;
use serde_json::Value;
use sha2::{Digest, Sha256};
use url::{Host, Url};

use self::minisign::{PublicKey, Signature};

const DEFAULT_REPO: &str = "NeuralNomadsAI/CodeNomad";
const MANIFEST_NAME: &str = "latest-rune.json";
const MANIFEST_SIG_NAME: &str = "latest-rune.json.sig";
const MAX_MANIFEST_BYTES: usize = 2 * 1024 * 1024;
const MAX_ARCHIVE_BYTES: usize = 256 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;
const MAX_RELEASE_PAGES: usize = 20;
const GITHUB_API_BASE: &str = "https://api.github.com";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Feed {
    Stable,
    Preview,
    Alpha,
}

impl Feed {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "stable" => Some(Self::Stable),
            "preview" => Some(Self::Preview),
            "alpha" => Some(Self::Alpha),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Preview => "preview",
            Self::Alpha => "alpha",
        }
    }

    fn resolve(explicit: Option<Self>, current_version: &str) -> Self {
        if let Some(feed) = explicit {
            return feed;
        }
        if let Ok(env_feed) = env::var("CODENOMAD_UPDATE_FEED")
            && let Some(parsed) = Self::parse(&env_feed)
        {
            return parsed;
        }
        if is_alpha_label(current_version) {
            Self::Alpha
        } else {
            let lower = current_version.to_ascii_lowercase();
            if lower.contains("-dev-") || lower.contains("-dev.") { Self::Preview } else { Self::Stable }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    pub feed: Option<Feed>,
    pub check_only: bool,
}

/// Parses `codenomad-rs upgrade [stable|preview|alpha] [--check] [--channel <feed>]`.
pub fn parse_subcommand(args: &[String]) -> Result<Options, String> {
    let mut feed = None;
    let mut check_only = false;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--check" => check_only = true,
            "--channel" => {
                let value = iter.next().ok_or("option '--channel <stable|preview|alpha>' argument missing")?;
                feed = Some(Feed::parse(value).ok_or_else(|| {
                    format!("unsupported update channel '{value}' (expected stable, preview, or alpha)")
                })?);
            }
            "-h" | "--help" => {
                return Err(
                    "Usage: codenomad-rs upgrade [stable|preview|alpha] [--check]\n       codenomad-rs --upgrade [stable|preview|alpha]"
                        .into(),
                );
            }
            other if other.starts_with("--channel=") => {
                let value = &other["--channel=".len()..];
                feed = Some(Feed::parse(value).ok_or_else(|| {
                    format!("unsupported update channel '{value}' (expected stable, preview, or alpha)")
                })?);
            }
            other if other.starts_with('-') => return Err(format!("unknown option '{other}' for upgrade")),
            other => {
                if feed.is_some() {
                    return Err(format!("unexpected extra argument '{other}' for upgrade"));
                }
                feed = Some(Feed::parse(other).ok_or_else(|| {
                    format!("unsupported update channel '{other}' (expected stable, preview, or alpha)")
                })?);
            }
        }
    }
    Ok(Options { feed, check_only })
}

/// Entrypoint for `codenomad-rs upgrade` / `codenomad-rs --upgrade`.
pub async fn command(options: Options) -> i32 {
    let repo = env::var("CODENOMAD_GITHUB_REPO")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_REPO.to_owned());
    let pubkey_raw = crate::config::UPDATER_PUBKEY.map(str::trim).filter(|s| !s.is_empty());
    let Some(pubkey_raw) = pubkey_raw else {
        eprintln!(
            "error: this codenomad-rs binary was built without a pinned updater public key (TAURI_UPDATER_PUBKEY)"
        );
        return 1;
    };
    let exe = match env::current_exe() {
        Ok(path) => path,
        Err(err) => {
            eprintln!("error: cannot locate current codenomad-rs executable: {err}");
            return 1;
        }
    };
    let target = match current_server_target() {
        Some(target) => target,
        None => {
            eprintln!("error: self-upgrade is not supported on this platform/architecture");
            return 1;
        }
    };
    let feed = Feed::resolve(options.feed, crate::config::VERSION);
    let ctx = Context {
        api_base: GITHUB_API_BASE.to_owned(),
        download_base: "https://github.com".to_owned(),
        repo,
        current_version: crate::config::VERSION.to_owned(),
        target: target.to_owned(),
        pubkey_raw: pubkey_raw.to_owned(),
        exe_path: exe,
        feed,
        check_only: options.check_only,
        allow_loopback_http: false,
    };
    match run(&ctx).await {
        Ok(Outcome::UpToDate(version)) => {
            println!("codenomad-rs {version} is already up to date ({}).", feed.as_str());
            0
        }
        Ok(Outcome::Available { current, next, tag }) => {
            println!("Update available ({}): {current} -> {next} ({tag})", feed.as_str());
            0
        }
        Ok(Outcome::Upgraded { from, to, tag }) => {
            println!("Upgraded codenomad-rs ({}): {from} -> {to} ({tag})", feed.as_str());
            println!("Restart any running codenomad-rs service to use the new version.");
            0
        }
        Err(err) => {
            eprintln!("error: {err}");
            1
        }
    }
}

struct Context {
    api_base: String,
    download_base: String,
    repo: String,
    current_version: String,
    target: String,
    pubkey_raw: String,
    exe_path: PathBuf,
    feed: Feed,
    check_only: bool,
    allow_loopback_http: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    UpToDate(String),
    Available { current: String, next: String, tag: String },
    Upgraded { from: String, to: String, tag: String },
}

#[derive(Clone, Debug)]
struct ReleaseRecord {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    published_at: Option<String>,
    assets: Vec<String>,
}

impl ReleaseRecord {
    fn version(&self) -> Option<&str> {
        tag_version(self.tag_name.as_str())
    }

    fn has_asset(&self, name: &str) -> bool {
        self.assets.iter().any(|a| a == name)
    }

    fn published_utc(&self) -> Option<jiff::Timestamp> {
        let raw = self.published_at.as_deref()?.trim();
        if raw.is_empty() {
            return None;
        }
        raw.parse().ok()
    }

    fn is_listed(&self) -> bool {
        !self.draft && self.version().is_some() && self.published_utc().is_some()
    }
}

/// Version embedded in a release tag — the `rune-v`/`v` stripping shared by every consumer.
fn tag_version(tag: &str) -> Option<&str> {
    let stripped = tag
        .strip_prefix("rune-v")
        .or_else(|| tag.strip_prefix("rune-V"))
        .or_else(|| tag.strip_prefix(['v', 'V']))
        .unwrap_or(tag);
    stripped.starts_with(|c: char| c.is_ascii_digit()).then_some(stripped)
}

fn parse_repository(repo: &str) -> Result<(&str, &str), String> {
    let mut parts = repo.trim().split('/');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(owner), Some(name), None)
            if !owner.is_empty()
                && !name.is_empty()
                && owner != "."
                && owner != ".."
                && name != "."
                && name != ".."
                && !owner.chars().any(char::is_whitespace)
                && !name.chars().any(char::is_whitespace) =>
        {
            Ok((owner, name))
        }
        _ => Err(format!("invalid GitHub repository '{repo}' (expected owner/name)")),
    }
}

fn current_server_target() -> Option<&'static str> {
    match (env::consts::OS, env::consts::ARCH) {
        ("linux", "x86_64") => Some("linux-x86_64-server"),
        ("linux", "aarch64") => Some("linux-aarch64-server"),
        ("macos", "aarch64") => Some("darwin-aarch64-server"),
        ("macos", "x86_64") => Some("darwin-x86_64-server"),
        ("windows", "x86_64") => Some("windows-x86_64-server"),
        _ => None,
    }
}

fn is_alpha_label(label: &str) -> bool {
    let Some((_, rest)) = label.split_once('-') else {
        return false;
    };
    let pre = rest.split_once('+').map_or(rest, |(p, _)| p);
    pre.split(['.', '-']).next().is_some_and(|tok| tok.eq_ignore_ascii_case("alpha"))
}

fn desktop_managed_dir(exe_dir: &Path) -> bool {
    if crate::host::macos_bundle_resources_dir(exe_dir).is_some() {
        return true;
    }
    exe_dir.join("codenomad-rune").exists() || exe_dir.join("codenomad-rune.exe").exists()
}

fn validate_url(raw: &str, allow_loopback_http: bool) -> Result<Url, String> {
    let parsed = Url::parse(raw.trim()).map_err(|e| format!("invalid update URL '{raw}': {e}"))?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("update URL must not contain embedded credentials".into());
    }
    let Some(host) = parsed.host() else {
        return Err("update URL is missing a host".into());
    };
    match parsed.scheme() {
        "https" => Ok(parsed),
        "http" if allow_loopback_http && is_loopback_host(&host) => Ok(parsed),
        scheme => Err(format!("update URL scheme '{scheme}' is not allowed (HTTPS required)")),
    }
}

fn is_loopback_host(host: &Host<&str>) -> bool {
    match host {
        Host::Ipv4(ip) => ip.is_loopback(),
        Host::Ipv6(ip) => ip.is_loopback(),
        Host::Domain(domain) => domain.eq_ignore_ascii_case("localhost"),
    }
}

/// Shared redirect policy: bounded hops, every target re-validated by `validate_url`
/// (HTTPS-only, loopback http only for fixtures, no embedded credentials).
fn redirect_policy(allow_loopback_http: bool) -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() >= MAX_REDIRECTS {
            return attempt.error("too many HTTP redirects");
        }
        match validate_url(attempt.url().as_str(), allow_loopback_http) {
            Ok(_) => attempt.follow(),
            Err(err) => attempt.error(err),
        }
    })
}

async fn run(ctx: &Context) -> Result<Outcome, String> {
    let pubkey = PublicKey::parse(&ctx.pubkey_raw)?;
    let (owner, repo_name) = parse_repository(&ctx.repo)?;
    let exe_dir = ctx.exe_path.parent().ok_or("executable has no parent directory")?;
    if !ctx.check_only && desktop_managed_dir(exe_dir) {
        return Err(
            "this codenomad-rs binary belongs to a CodeNomad desktop installation; update through the desktop app instead"
                .into(),
        );
    }

    let allow_http = ctx.allow_loopback_http;
    let mut client_builder = Client::builder()
        .user_agent(format!("codenomad-rs/{}", ctx.current_version))
        .timeout(Duration::from_secs(120))
        .redirect(redirect_policy(allow_http));
    if allow_http {
        client_builder = client_builder.no_proxy();
    }
    let client = client_builder.build().map_err(|e| format!("failed to build HTTP client: {e}"))?;

    let free = free::discover(
        &client,
        &ctx.api_base,
        owner,
        repo_name,
        &ctx.current_version,
        ctx.feed,
        ctx.allow_loopback_http,
    )
    .await?;
    let candidate: ReleaseRecord = match free {
        free::FreeDiscovery::Decided(Some(record)) => record,
        free::FreeDiscovery::Decided(None) => return Ok(Outcome::UpToDate(ctx.current_version.clone())),
        free::FreeDiscovery::Miss => match api_walk_candidate(&client, ctx, owner, repo_name).await? {
            Some(candidate) => candidate,
            None => return Ok(Outcome::UpToDate(ctx.current_version.clone())),
        },
    };

    let manifest_url = release_asset_url(&ctx.download_base, owner, repo_name, &candidate.tag_name, MANIFEST_NAME)?;
    let manifest_bytes = download_bounded(&client, &manifest_url, MAX_MANIFEST_BYTES, ctx.allow_loopback_http).await?;

    let cand_version = candidate.version().ok_or("selected release has no version")?.to_owned();
    let requires_sig = ctx.feed == Feed::Stable || Version::parse(&cand_version).is_ok_and(|v| v.pre.is_empty());
    if candidate.has_asset(MANIFEST_SIG_NAME) || requires_sig {
        let sig_url = release_asset_url(&ctx.download_base, owner, repo_name, &candidate.tag_name, MANIFEST_SIG_NAME)?;
        let sig_bytes = download_bounded(&client, &sig_url, 64 * 1024, ctx.allow_loopback_http)
            .await
            .map_err(|e| format!("missing or unreadable {MANIFEST_SIG_NAME}: {e}"))?;
        let sig_text = std::str::from_utf8(&sig_bytes).map_err(|_| "manifest signature is not valid UTF-8")?;
        let sig = Signature::parse(sig_text)?;
        sig.verify_bytes(&pubkey, &manifest_bytes, &cand_version)?;
    }

    let entry = parse_manifest_target(&manifest_bytes, &ctx.target, &cand_version, ctx.allow_loopback_http)?;
    if requires_sig && entry.sha256.is_none() {
        return Err(format!(
            "signed release {cand_version} manifest target '{}' is missing required sha256",
            ctx.target
        ));
    }
    let artifact_sig = Signature::parse(&entry.signature)?;
    artifact_sig.check_header(&pubkey, &entry.version)?;

    if ctx.check_only {
        return Ok(Outcome::Available {
            current: ctx.current_version.clone(),
            next: entry.version,
            tag: candidate.tag_name.clone(),
        });
    }

    let archive_bytes = download_bounded(&client, &entry.url, MAX_ARCHIVE_BYTES, ctx.allow_loopback_http).await?;
    if let Some(expected_sha) = entry.sha256.as_deref() {
        let actual_sha = hex_sha256(&archive_bytes);
        if actual_sha != expected_sha {
            return Err(format!("SHA-256 mismatch for {}: expected {expected_sha}, got {actual_sha}", ctx.target));
        }
    }
    artifact_sig.verify_bytes(&pubkey, &archive_bytes, &entry.version)?;

    let is_zip = entry.url.path().to_ascii_lowercase().ends_with(".zip");
    let exe = ctx.exe_path.clone();
    tokio::task::spawn_blocking(move || install_staged(&exe, &archive_bytes, is_zip))
        .await
        .map_err(|e| format!("upgrade install task failed: {e}"))??;
    Ok(Outcome::Upgraded { from: ctx.current_version.clone(), to: entry.version, tag: candidate.tag_name.clone() })
}

/// The free-path miss fallback: the existing API page walk — newest eligible release, the
/// Preview|Alpha installed baseline (the by-tag probe when the pages lack the running
/// version), gated through the shared `select_candidate_with_installed`. `Ok(None)` = up to date.
async fn api_walk_candidate(
    client: &Client,
    ctx: &Context,
    owner: &str,
    repo_name: &str,
) -> Result<Option<ReleaseRecord>, String> {
    let releases = fetch_releases(client, &ctx.api_base, owner, repo_name, ctx.feed, ctx.allow_loopback_http).await?;
    let Some(newest) = newest_eligible_release(&releases, ctx.feed) else {
        return Ok(None);
    };
    if newest.version() == Some(ctx.current_version.as_str()) {
        return Ok(None);
    }
    let installed_record = if matches!(ctx.feed, Feed::Preview | Feed::Alpha)
        && !releases
            .iter()
            .any(|r| r.is_listed() && r.has_asset(MANIFEST_NAME) && r.version() == Some(ctx.current_version.as_str()))
    {
        fetch_installed_release(client, &ctx.api_base, owner, repo_name, &ctx.current_version, ctx.allow_loopback_http)
            .await?
    } else {
        None
    };
    Ok(select_candidate_with_installed(&releases, installed_record.as_ref(), &ctx.current_version, ctx.feed)?.cloned())
}

struct TargetEntry {
    version: String,
    url: Url,
    signature: String,
    sha256: Option<String>,
}

fn parse_manifest_target(
    body: &[u8],
    target: &str,
    expected_version: &str,
    allow_loopback_http: bool,
) -> Result<TargetEntry, String> {
    let root: Value = serde_json::from_slice(body).map_err(|e| format!("invalid {MANIFEST_NAME} JSON: {e}"))?;
    let version = root
        .get("version")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("{MANIFEST_NAME} is missing 'version'"))?;
    if version != expected_version {
        return Err(format!("{MANIFEST_NAME} version '{version}' does not match release '{expected_version}'"));
    }
    let platforms = root
        .get("platforms")
        .and_then(Value::as_object)
        .ok_or_else(|| format!("{MANIFEST_NAME} is missing 'platforms' object"))?;
    let entry = platforms
        .get(target)
        .and_then(Value::as_object)
        .ok_or_else(|| format!("release {expected_version} does not contain standalone server target '{target}'"))?;
    let url_raw = entry
        .get("url")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("manifest target '{target}' is missing 'url'"))?;
    let url = validate_url(url_raw, allow_loopback_http)?;
    let signature = entry
        .get("signature")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("manifest target '{target}' is missing 'signature'"))?
        .to_owned();
    let sha256 = match entry.get("sha256").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => {
            let clean = raw.strip_prefix("sha256:").unwrap_or(raw).to_ascii_lowercase();
            if clean.len() != 64 || !clean.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(format!("invalid sha256 digest in manifest for '{target}'"));
            }
            Some(clean)
        }
        None => None,
    };
    Ok(TargetEntry { version: version.to_owned(), url, signature, sha256 })
}

fn newest_eligible_release(releases: &[ReleaseRecord], feed: Feed) -> Option<&ReleaseRecord> {
    let eligible: Vec<&ReleaseRecord> =
        releases.iter().filter(|r| r.is_listed() && r.has_asset(MANIFEST_NAME)).collect();
    match feed {
        Feed::Stable => eligible
            .into_iter()
            .filter(|r| !r.prerelease)
            .filter_map(|r| {
                let v = Version::parse(r.version()?).ok()?;
                v.pre.is_empty().then_some((v, r))
            })
            .max_by(|(a, ar), (b, br)| a.cmp_precedence(b).then_with(|| ar.published_utc().cmp(&br.published_utc())))
            .map(|(_, r)| r),
        Feed::Preview => {
            eligible.into_iter().filter(|r| !is_alpha_label(&r.tag_name)).max_by_key(|r| r.published_utc())
        }
        Feed::Alpha => eligible.into_iter().max_by_key(|r| r.published_utc()),
    }
}

#[cfg(test)]
fn select_candidate<'a>(
    releases: &'a [ReleaseRecord],
    current_version: &str,
    feed: Feed,
) -> Result<Option<&'a ReleaseRecord>, String> {
    select_candidate_with_installed(releases, None, current_version, feed)
}

fn select_candidate_with_installed<'a>(
    releases: &'a [ReleaseRecord],
    installed_fallback: Option<&'a ReleaseRecord>,
    current_version: &str,
    feed: Feed,
) -> Result<Option<&'a ReleaseRecord>, String> {
    let Some(newest) = newest_eligible_release(releases, feed) else {
        return Ok(None);
    };
    let next_ver_str = newest.version().ok_or("candidate release has no version")?;
    if next_ver_str == current_version {
        return Ok(None);
    }
    let current =
        Version::parse(current_version).map_err(|_| format!("invalid installed version '{current_version}'"))?;
    let next =
        Version::parse(next_ver_str).map_err(|_| format!("invalid candidate release version '{next_ver_str}'"))?;

    if matches!(feed, Feed::Preview | Feed::Alpha) {
        let installed = releases
            .iter()
            .find(|r| r.is_listed() && r.has_asset(MANIFEST_NAME) && r.version() == Some(current_version))
            .or_else(|| installed_fallback.filter(|r| r.is_listed() && r.version() == Some(current_version)));
        if let Some(installed) = installed
            && let (Some(inst_at), Some(next_at)) = (installed.published_utc(), newest.published_utc())
        {
            return if next_at > inst_at { Ok(Some(newest)) } else { Ok(None) };
        }
    }

    if next.cmp_precedence(&current).is_gt() { Ok(Some(newest)) } else { Ok(None) }
}

fn parse_release_record(item: &Value) -> ReleaseRecord {
    let tag_name = item["tag_name"].as_str().unwrap_or_default().to_owned();
    let draft = item["draft"].as_bool().unwrap_or(true);
    let prerelease = item["prerelease"].as_bool().unwrap_or(false);
    let published_at = item["published_at"].as_str().map(str::to_owned);
    let assets = item["assets"]
        .as_array()
        .map(|list| list.iter().filter_map(|a| a["name"].as_str().map(str::to_owned)).collect())
        .unwrap_or_default();
    ReleaseRecord { tag_name, draft, prerelease, published_at, assets }
}

fn api_repo_url(
    api_base: &str,
    owner: &str,
    repo: &str,
    tail: &[&str],
    allow_loopback_http: bool,
) -> Result<Url, String> {
    let mut url = validate_url(api_base, allow_loopback_http)?;
    url.set_query(None);
    url.set_fragment(None);
    {
        let mut segs = url.path_segments_mut().map_err(|_| "API base URL cannot have path segments")?;
        segs.clear();
        segs.push("repos");
        segs.push(owner);
        segs.push(repo);
        for segment in tail {
            segs.push(segment);
        }
    }
    Ok(url)
}

async fn fetch_releases(
    client: &Client,
    api_base: &str,
    owner: &str,
    repo: &str,
    feed: Feed,
    allow_loopback_http: bool,
) -> Result<Vec<ReleaseRecord>, String> {
    let mut out = Vec::new();
    for page in 1..=MAX_RELEASE_PAGES {
        let mut url = api_repo_url(api_base, owner, repo, &["releases"], allow_loopback_http)?;
        url.query_pairs_mut().append_pair("per_page", "100").append_pair("page", &page.to_string());
        let bytes = download_bounded(client, &url, 16 * 1024 * 1024, allow_loopback_http).await?;
        let parsed: Value = serde_json::from_slice(&bytes).map_err(|e| format!("invalid GitHub releases JSON: {e}"))?;
        let Some(arr) = parsed.as_array() else {
            return Err("GitHub releases response was not an array".into());
        };
        if arr.is_empty() {
            break;
        }
        let mut page_has_candidate = false;
        for item in arr {
            let record = parse_release_record(item);
            if matches!(feed, Feed::Preview | Feed::Alpha)
                && record.is_listed()
                && record.has_asset(MANIFEST_NAME)
                && (feed == Feed::Alpha || !is_alpha_label(&record.tag_name))
            {
                page_has_candidate = true;
            }
            out.push(record);
        }
        if arr.len() < 100 || (matches!(feed, Feed::Preview | Feed::Alpha) && page_has_candidate) {
            break;
        }
    }
    Ok(out)
}

async fn fetch_installed_release(
    client: &Client,
    api_base: &str,
    owner: &str,
    repo: &str,
    current_version: &str,
    allow_loopback_http: bool,
) -> Result<Option<ReleaseRecord>, String> {
    let prefixes: &[&str] = if !current_version.contains('-') { &["rune-v", "v"] } else { &["v"] };
    for prefix in prefixes {
        let tag = format!("{prefix}{current_version}");
        let url = api_repo_url(api_base, owner, repo, &["releases", "tags", &tag], allow_loopback_http)?;
        let Some(bytes) = download_optional_bounded(client, &url, 2 * 1024 * 1024, allow_loopback_http).await? else {
            continue;
        };
        let parsed: Value = serde_json::from_slice(&bytes).map_err(|e| format!("invalid GitHub release JSON: {e}"))?;
        let record = parse_release_record(&parsed);
        if record.is_listed() && record.version() == Some(current_version) {
            return Ok(Some(record));
        }
        if !record.draft && record.version() == Some(current_version) {
            return Err(format!("installed release '{tag}' has missing or invalid published_at timestamp"));
        }
    }
    Ok(None)
}

fn release_asset_url(base: &str, owner: &str, repo: &str, tag: &str, asset: &str) -> Result<Url, String> {
    let mut url = Url::parse(base).map_err(|e| format!("invalid download base URL: {e}"))?;
    {
        let mut segs = url.path_segments_mut().map_err(|_| "download base URL cannot have path segments")?;
        segs.clear();
        segs.extend([owner, repo, "releases", "download", tag, asset]);
    }
    Ok(url)
}

async fn download_optional_bounded(
    client: &Client,
    url: &Url,
    limit: usize,
    allow_loopback_http: bool,
) -> Result<Option<Vec<u8>>, String> {
    validate_url(url.as_str(), allow_loopback_http)?;
    let mut resp = client
        .get(url.clone())
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| format!("request to {url} failed: {e}"))?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !resp.status().is_success() {
        return Err(format!("HTTP {} fetching {url}", resp.status()));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| format!("read error from {url}: {e}"))? {
        if bytes.len().saturating_add(chunk.len()) > limit {
            return Err(format!("response from {url} exceeded {limit} byte limit"));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(Some(bytes))
}

async fn download_bounded(
    client: &Client,
    url: &Url,
    limit: usize,
    allow_loopback_http: bool,
) -> Result<Vec<u8>, String> {
    validate_url(url.as_str(), allow_loopback_http)?;
    let mut resp = client
        .get(url.clone())
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| format!("request to {url} failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {} fetching {url}", resp.status()));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| format!("read error from {url}: {e}"))? {
        if bytes.len().saturating_add(chunk.len()) > limit {
            return Err(format!("response from {url} exceeded {limit} byte limit"));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn hex_sha256(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn install_staged(exe_path: &Path, archive_bytes: &[u8], is_zip: bool) -> Result<(), String> {
    let dir = exe_path.parent().ok_or("executable has no parent directory")?;
    let bin_name = if cfg!(windows) { "codenomad-rs.exe" } else { "codenomad-rs" };

    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis();
    let pid = std::process::id();
    let stage = dir.join(format!(".codenomad-upgrade-stage-{pid}-{stamp}"));
    let backup = dir.join(format!(".codenomad-upgrade-backup-{pid}-{stamp}"));

    archive::extract(archive_bytes, is_zip, &stage)?;

    let staged_bin = stage.join(bin_name);
    let staged_public = stage.join("public");
    let staged_plugins = stage.join("plugins");
    if !staged_bin.is_file() || !staged_public.join("index.html").is_file() || !staged_plugins.is_dir() {
        let _ = fs::remove_dir_all(&stage);
        return Err("server archive is incomplete (missing codenomad-rs, public/index.html, or plugins/)".into());
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&staged_bin, fs::Permissions::from_mode(0o755));
    }

    fs::create_dir(&backup).map_err(|e| {
        let _ = fs::remove_dir_all(&stage);
        format!("cannot create backup directory: {e}")
    })?;

    let target_public = dir.join("public");
    let target_plugins = dir.join("plugins");
    let backup_public = backup.join("public");
    let backup_plugins = backup.join("plugins");
    let backup_bin = if cfg!(windows) { exe_path.with_added_extension("old") } else { backup.join(bin_name) };
    #[cfg(windows)]
    let prior = backup.join("previous");

    // Record both halves of the swap: a newly installed directory may have had no predecessor.
    let mut undo: Vec<(&Path, &Path)> = Vec::new();
    let result: Result<(), String> = (|| {
        for (target, saved) in [(&target_public, &backup_public), (&target_plugins, &backup_plugins)] {
            if target.try_exists().map_err(|e| format!("inspect {}: {e}", target.display()))? {
                fs::rename(target, saved).map_err(|e| format!("backup {}: {e}", target.display()))?;
                undo.push((saved, target));
            }
        }
        #[cfg(windows)]
        if backup_bin.is_file() {
            fs::rename(&backup_bin, &prior).map_err(|e| format!("backup {}: {e}", backup_bin.display()))?;
            undo.push((&prior, &backup_bin));
        }
        fs::rename(exe_path, &backup_bin).map_err(|e| format!("backup {}: {e}", exe_path.display()))?;
        undo.push((&backup_bin, exe_path));
        for (source, target) in [(&staged_public, &target_public), (&staged_plugins, &target_plugins)] {
            fs::rename(source, target).map_err(|e| format!("install {}: {e}", target.display()))?;
            undo.push((target, source));
        }
        fs::rename(&staged_bin, exe_path).map_err(|e| format!("install {}: {e}", exe_path.display()))?;
        Ok(())
    })();

    if let Err(err) = result {
        let restored = rollback(undo);
        let _ = fs::remove_dir_all(&stage);
        restored.map_err(|failure| format!("{err}; rollback incomplete: {failure}"))?;
        let _ = fs::remove_dir(&backup);
        return Err(err);
    }

    let _ = fs::remove_dir_all(&stage);
    let _ = fs::remove_dir_all(&backup);
    #[cfg(windows)]
    let _ = fs::remove_file(&backup_bin);
    Ok(())
}

fn rollback(undo: Vec<(&Path, &Path)>) -> Result<(), String> {
    let mut failures = Vec::new();
    for (from, to) in undo.into_iter().rev() {
        let result = match fs::symlink_metadata(to) {
            Ok(_) => Err(std::io::ErrorKind::AlreadyExists.into()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => fs::rename(from, to),
            Err(e) => Err(e),
        };
        if let Err(e) = result {
            failures.push(format!("{} -> {}: {e}", from.display(), to.display()));
        }
    }
    if failures.is_empty() { Ok(()) } else { Err(failures.join("; ")) }
}
