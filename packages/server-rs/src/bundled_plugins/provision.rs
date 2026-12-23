//! Bundled plugin provisioning, after the reference
//! `opencode/desktop-plugin-{paths,installation,provisioning}.ts`.
//!
//! Always the reference set under `serve`, like the reference; the positional
//! launch opts in with `CNRS_PROVISION_PLUGINS` (`1` = the reference set, see
//! `selected`, or a comma list). Payloads (`codenomad/plugin.mjs`, optional
//! Missions `missions/provider.mjs`) come from `../Resources/plugins` in a
//! macOS `.app` bundle, else the packaged TypeScript build's `dist/plugins/`
//! beside the binary, else `plugins/` (positional launch: `CNRS_PLUGIN_ASSETS`
//! first). `lifecycle` runs it on every daemon connection.
//! The discovery root is the one the connected daemon reports through
//! `GET /api/config`, never this process's environment. Payloads are
//! content-addressed (`<sha256>.mjs`) in the sibling `.codenomad/<root-hash>/`
//! namespace and never deleted, so a running daemon keeps the copy it loaded
//! while the managed shim moves to a new payload. `CNRS_PLUGIN_PROFILE_ROOT`
//! optionally confines the discovery root (test benches).

use super::artifact;
use crate::Shared;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    env, fs, io,
    path::{Component, Path, PathBuf},
};

#[path = "provision_storage.rs"]
mod storage;
use storage::Discovery;

/// In provisioning order: the unified desktop plugin, then Missions.
pub const FEATURES: [&str; 2] = ["codenomad", "missions"];
const RETIRED_FEATURES: [&str; 3] = ["session-pruning", "automation", "memory"];
const MAX_BUNDLE: u64 = 32 * 1024 * 1024;
const MAX_PRESENCE_DIRS: usize = 8;

#[derive(Debug, Clone, PartialEq)]
pub struct Paths {
    pub config: PathBuf,
    pub data: PathBuf,
}

/// `path.win32.normalize` / `path.posix.normalize` (lexical; keeps a trailing separator).
fn normalize(raw: &str) -> String {
    let sep = if cfg!(windows) { '\\' } else { '/' };
    let text = if cfg!(windows) { raw.replace('/', "\\") } else { raw.to_owned() };
    let mut out: Vec<String> = Vec::new();
    let mut prefix = String::new();
    for component in Path::new(&text).components() {
        match component {
            Component::Prefix(p) => prefix = p.as_os_str().to_string_lossy().into_owned(),
            Component::RootDir => prefix.push(sep),
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(n) => out.push(n.to_string_lossy().into_owned()),
        }
    }
    let mut joined = prefix + &out.join(&sep.to_string());
    if (text.ends_with(sep)) && !joined.ends_with(sep) {
        joined.push(sep);
    }
    joined
}

/// Sibling namespace of the authenticated discovery root (`desktop-plugin-paths.ts`).
pub fn namespace(directory: &str) -> Result<Paths, String> {
    if !Path::new(directory).is_absolute() || directory.contains('\0') {
        return Err("Connected OpenCode daemon did not report an absolute global plugin discovery directory".into());
    }
    let config = normalize(directory);
    let parent = Path::new(&config).parent().ok_or("OpenCode discovery root has no unwatched parent")?;
    let identity = if cfg!(windows) { config.to_lowercase() } else { config.clone() };
    let basename = Path::new(&config).file_name().and_then(|name| name.to_str());
    let sibling = if basename.is_some_and(|name| name.eq_ignore_ascii_case(".codenomad")) {
        ".codenomad-plugins"
    } else {
        ".codenomad"
    };
    let data = parent.join(sibling).join(artifact::sha256_hex(identity.as_bytes()));
    Ok(Paths { config: config.into(), data })
}

fn within(directory: &Path, root: &Path) -> bool {
    let fold = |p: &Path| {
        let s = p.to_string_lossy().into_owned();
        PathBuf::from(if cfg!(windows) { s.to_lowercase() } else { s })
    };
    fold(directory).starts_with(fold(root))
}

fn marker(feature: &str) -> String {
    format!("// Managed by CodeNomad: {} lifecycle v1\n", feature.replace('-', " "))
}

fn entry_name(feature: &str) -> String {
    if feature == "codenomad" { "codenomad.ts".to_owned() } else { format!("codenomad-{feature}.ts") }
}

fn export_name(feature: &str) -> &'static str {
    if feature == "missions" { "missionsPlugin" } else { "desktopPlugin" }
}

struct Storage {
    directory: PathBuf,
    presence: Vec<PathBuf>,
}

/// `parseManagedDesktopPluginEntry`: only the installer's exact generated shim.
fn parse_entry(feature: &str, source: &str) -> Result<Option<Storage>, String> {
    let invalid = |what: &str| Err(format!("Invalid managed CodeNomad plugin {what}"));
    let Some(rest) = source.strip_prefix(&marker(feature)) else { return Ok(None) };
    let shape = regex::Regex::new(
        r#"^import \{ (desktopPlugin|missionsPlugin) \} from ("(?:[^"\\]|\\.)*")\nexport default (desktopPlugin|missionsPlugin)\((.+)\)\n$"#,
    )
    .expect("static entry pattern");
    let Some(m) = shape.captures(rest) else { return invalid("entry") };
    let export_name = &m[1];
    if export_name != &m[3] || (export_name == "missionsPlugin" && feature != "missions") {
        return invalid("entry");
    }
    let url: String = serde_json::from_str(&m[2]).map_err(|_| "Invalid managed CodeNomad plugin entry")?;
    let args: Vec<Value> =
        serde_json::from_str(&format!("[{}]", &m[4])).map_err(|_| "Invalid managed CodeNomad plugin arguments")?;
    if args.is_empty() || args.len() > 2 {
        return invalid("arguments");
    }
    let dirs: Vec<Value> = match &args[0] {
        Value::String(_) => vec![args[0].clone()],
        Value::Array(list) => list.clone(),
        _ => vec![],
    };
    let presence: Vec<PathBuf> = dirs.iter().filter_map(Value::as_str).map(PathBuf::from).collect();
    if presence.is_empty()
        || presence.len() > MAX_PRESENCE_DIRS
        || presence.len() != dirs.len()
        || !presence.iter().all(|d| {
            d.is_absolute()
                && !d.to_string_lossy().contains('\0')
                && d.file_name().is_some_and(|n| n == "presence")
                && d.parent().and_then(Path::file_name).is_some_and(|n| n == feature)
        })
    {
        return invalid("presence");
    }
    let directory = presence[0].parent().expect("checked").to_path_buf();
    let shared_bundle_dir = (feature == "missions" && export_name == "missionsPlugin")
        .then(|| directory.parent().map(|p| p.join("codenomad")))
        .flatten();
    let parsed = reqwest::Url::parse(&url).map_err(|_| "Invalid managed CodeNomad plugin storage")?;
    let plugin = (parsed.scheme() == "file"
        && parsed.query().is_none()
        && parsed.fragment().is_none()
        && (cfg!(windows) || parsed.host_str().unwrap_or("").is_empty()))
    .then(|| parsed.to_file_path().ok())
    .flatten();
    let hashed = |p: &Path, suffix: &str| {
        p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
            n.strip_suffix(suffix)
                .is_some_and(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
        })
    };
    let Some(plugin) = plugin.filter(|p| {
        let valid_dir = p.parent() == Some(directory.as_path())
            || shared_bundle_dir.as_deref().is_some_and(|dir| p.parent() == Some(dir));
        valid_dir && hashed(p, ".mjs")
    }) else {
        return invalid("storage");
    };
    if let Some(artifacts) = args.get(1) {
        let roles = artifacts.as_object().map(|o| {
            let mut k: Vec<_> = o.keys().cloned().collect();
            k.sort();
            k
        });
        let expected: &[(&str, &str)] = match roles.as_deref() {
            Some([r]) if feature == "missions" && r == "runtime" => &[("runtime", ".mjs")],
            Some([p, r]) if feature == "missions" && p == "provider" && r == "runtime" => {
                &[("provider", ".provider.mjs"), ("runtime", ".mjs")]
            }
            _ => return invalid("Missions artifacts"),
        };
        for &(role, suffix) in expected {
            let a = &artifacts[role];
            let ok = a.as_object().is_some_and(|o| o.len() == 2)
                && a["sha256"].as_str().is_some_and(|h| {
                    h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                })
                && a["file"].as_str().is_some_and(|f| {
                    let f = Path::new(f);
                    let valid_parent =
                        if role == "provider" { f.parent() == Some(directory.as_path()) } else { f == plugin };
                    valid_parent
                        && f.file_name().and_then(|n| n.to_str())
                            == Some(&format!("{}{suffix}", a["sha256"].as_str().unwrap_or("")))
                });
            if !ok {
                return invalid("Missions artifacts");
            }
        }
    }
    Ok(Some(Storage { directory, presence }))
}

/// One installed feature: its payload hash, shim and owned backend lease.
#[derive(Debug, Clone)]
pub struct Installed {
    pub feature: &'static str,
    pub sha256: String,
    pub provider: Option<String>,
    pub entry: PathBuf,
    pub lease: PathBuf,
    shim_source: String,
    storage_id: artifact::Identity,
}

/// Attestation read from `<lease>.ready` against the expected bundle SHA-256.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadyState {
    Missing,
    Matching,
    Stale(Option<String>),
}

fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Reads `<lease>.ready` and checks whether the active daemon plugin attests `expected_sha256`.
pub fn check_ready_marker(lease: &Path, expected_sha256: &str) -> ReadyState {
    let marker = ready_marker(lease);
    let Some(bytes) = artifact::read_regular_nofollow(&marker, 1024) else {
        return ReadyState::Missing;
    };
    if bytes.is_empty() {
        return ReadyState::Stale(None);
    }
    let Some(doc) = serde_json::from_slice::<Value>(&bytes).ok() else {
        return ReadyState::Stale(None);
    };
    if doc.get("version").and_then(Value::as_u64) != Some(1) {
        return ReadyState::Stale(None);
    }
    match doc.get("sha256").and_then(Value::as_str).filter(|s| is_sha256_hex(s)) {
        Some(active) if active == expected_sha256 => ReadyState::Matching,
        Some(active) => ReadyState::Stale(Some(active.to_owned())),
        None => ReadyState::Stale(None),
    }
}

impl Installed {
    /// Atomically rewrites the managed shim with identical content to re-trigger OpenCode's
    /// plugin watcher without disturbing active sessions or terminals.
    pub fn nudge_shim(&self) -> io::Result<()> {
        crate::bench::checked_fixture_path(&self.entry)?;
        if read_regular_shim(&self.entry)?.as_deref() == Some(self.shim_source.as_str()) {
            artifact::write_replacing(&self.entry, self.shim_source.as_bytes())?;
        }
        Ok(())
    }
}

/// `installDesktopPluginPresence` without the readiness challenge files
/// (Rust polls the native plugin catalogue instead, `pending::await_plugin`).
/// `isLegacyAutomationPlugin`: the pre-lifecycle entry re-exporting the server's
/// own `opencode/automation-plugin.{js,ts}`, which the managed shim replaces.
pub fn legacy_automation(source: &str) -> bool {
    let shape = regex::Regex::new(r#"^export \{ default \} from ("(?:[^"\\]|\\.)*")\s*$"#).expect("static pattern");
    let Some(m) = shape.captures(source) else { return false };
    let Some(url) = serde_json::from_str::<String>(&m[1]).ok().and_then(|u| reqwest::Url::parse(&u).ok()) else {
        return false;
    };
    let tail = regex::Regex::new(r"(?:/server/dist|/packages/server/src)/opencode/automation-plugin\.(?:js|ts)$")
        .expect("static pattern");
    url.scheme() == "file" && tail.is_match(url.path())
}

/// `lease` is the backend's current lease content (empty when it requests nothing).
fn read_regular_shim(path: &Path) -> io::Result<Option<String>> {
    use std::io::Read;
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = match options.open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    if !file.metadata()?.is_file() {
        return Err(io::Error::other(format!("Plugin entry is not a regular file: {}", path.display())));
    }
    let mut content = String::new();
    const MAX_SHIM: u64 = 256 * 1024;
    file.take(MAX_SHIM + 1).read_to_string(&mut content)?;
    if content.len() as u64 > MAX_SHIM {
        return Err(io::Error::other(format!("Existing plugin entry exceeds size limit: {}", path.display())));
    }
    Ok(Some(content))
}

/// The two generated shims require sibling storage. Prefer retained Missions storage
/// (including its carrier provider), then the desktop namespace, then the default.
fn storage_directory(feature: &str, paths: &Paths, storage: Option<&Storage>, root: &Discovery) -> io::Result<PathBuf> {
    let retained = match storage {
        Some(s) if root.reusable(&s.directory)? => Some(s),
        _ => None,
    };
    let peer = match feature {
        "codenomad" => Some("missions"),
        "missions" if retained.is_none() => Some("codenomad"),
        _ => None,
    };
    if let Some(peer) = peer {
        let entry = paths.config.join("plugins").join(entry_name(peer));
        crate::bench::checked_fixture_path(&entry)?;
        if let Some(bytes) = artifact::read_regular_nofollow(&entry, 256 * 1024)
            && let Ok(source) = std::str::from_utf8(&bytes)
            && let Ok(Some(peer)) = parse_entry(peer, source)
            && root.reusable(&peer.directory)?
        {
            return Ok(peer.directory.with_file_name(feature));
        }
    }
    Ok(retained.map_or_else(|| paths.data.join(feature), |s| s.directory.clone()))
}

/// Retire only managed shims after the unified entry is available. A failed
/// publication must leave the previous providers discoverable.
pub fn retire_shims(paths: &Paths, features: &[&str]) -> io::Result<()> {
    let plugins_dir = paths.config.join("plugins");
    for &legacy in features {
        let path = plugins_dir.join(format!("codenomad-{legacy}.ts"));
        crate::bench::checked_fixture_path(&path)?;
        let Some(bytes) = artifact::read_regular_nofollow(&path, 256 * 1024) else {
            continue;
        };
        let Ok(content) = std::str::from_utf8(&bytes) else {
            continue;
        };
        let managed = matches!(parse_entry(legacy, content), Ok(Some(_)))
            || (legacy == "automation" && legacy_automation(content));
        if managed
            && let Err(e) = fs::remove_file(&path)
            && e.kind() != io::ErrorKind::NotFound
        {
            return Err(e);
        }
    }
    Ok(())
}

#[cfg(test)]
pub fn install(
    feature: &'static str,
    bundle: &[u8],
    provider: Option<&[u8]>,
    paths: &Paths,
    lease_content: &str,
) -> io::Result<Installed> {
    install_checked(feature, bundle, provider, paths, lease_content, || true, &mut Vec::new())
}

pub fn install_checked(
    feature: &'static str,
    bundle: &[u8],
    provider: Option<&[u8]>,
    paths: &Paths,
    lease_content: &str,
    still_current: impl Fn() -> bool,
    stranded: &mut Vec<Installed>,
) -> io::Result<Installed> {
    let fail = |m: String| io::Error::other(m);
    if !still_current() {
        return Err(fail("OpenCode connection replaced before plugin installation".into()));
    }
    if provider.is_some() && feature != "missions" {
        return Err(fail("Local carrier provider requires Missions".into()));
    }
    let marker = marker(feature);
    let hash = artifact::sha256_hex(bundle);
    let entry = paths.config.join("plugins").join(entry_name(feature));
    crate::bench::checked_fixture_path(&entry)?;
    let existing = read_regular_shim(&entry)?;
    if existing.as_ref().is_some_and(|s| !s.starts_with(&marker) && !(feature == "automation" && legacy_automation(s)))
    {
        return Err(fail(format!("Existing plugin entry is not managed by CodeNomad: {}", entry.display())));
    }
    let storage = match &existing {
        Some(s) => parse_entry(feature, s).map_err(fail)?,
        None => None,
    };
    if let Some(storage) = &storage {
        crate::bench::checked_fixture_path(&storage.directory)?;
        for presence in &storage.presence {
            crate::bench::checked_fixture_path(presence)?;
        }
    }
    let root = Discovery::new(&paths.config)?;
    let directory = storage_directory(feature, paths, storage.as_ref(), &root)?;
    let bundle_dir = if feature == "missions" { directory.with_file_name("codenomad") } else { directory.clone() };
    let leases = directory.join("presence");
    root.outside(&directory)?;
    root.outside(&leases)?;
    if directory != bundle_dir {
        root.outside(&bundle_dir)?;
    }
    let plugin = bundle_dir.join(format!("{hash}.mjs"));
    let url = reqwest::Url::from_file_path(&plugin).map_err(|_| fail("Plugin path has no file URL".into()))?;
    let mut seen = HashSet::new();
    let presence: Vec<String> = std::iter::once(leases.clone())
        .chain(storage.iter().flat_map(|s| s.presence.clone()))
        .map(|p| p.to_string_lossy().into_owned())
        .filter(|p| seen.insert(p.clone()))
        .collect();
    if presence.len() > MAX_PRESENCE_DIRS {
        return Err(io::Error::other("Too many managed CodeNomad plugin presence directories"));
    }
    let provider_hash = provider.map(artifact::sha256_hex);
    let provider_file = provider_hash.as_ref().map(|h| directory.join(format!("{h}.provider.mjs")));
    let presence_arg = if presence.len() == 1 { json!(presence[0]) } else { json!(presence) };
    let artifacts = provider_hash.as_ref().map(|h| {
        json!({"provider":{"file":provider_file.as_ref().unwrap(),"sha256":h},"runtime":{"file":plugin,"sha256":hash}})
    });
    let export = export_name(feature);
    let source = format!(
        "{marker}import {{ {export} }} from {}\nexport default {export}({}{})\n",
        json!(url.as_str()),
        presence_arg,
        artifacts.map(|a| format!(", {a}")).unwrap_or_default()
    );
    fs::create_dir_all(&leases)?;
    fs::create_dir_all(&bundle_dir)?;
    fs::create_dir_all(entry.parent().expect("entry has a parent"))?;
    let storage_id = root.feature_identity(&directory)?;
    // Immutable, content-addressed payloads keep running instances independent of upgrades.
    let mut runtime_id = artifact::install(&plugin, bundle, &hash)?;
    let mut provider_id = match (provider, &provider_file, &provider_hash) {
        (Some(bytes), Some(file), Some(h)) => Some(artifact::install(file, bytes, h)?),
        _ => None,
    };
    let assert_payloads = |runtime_id: &mut _, provider_id: &mut Option<_>| -> io::Result<()> {
        artifact::assert_unchanged(&plugin, runtime_id, bundle, &hash)?;
        if let (Some(id), Some(file), Some(bytes), Some(h)) =
            (provider_id.as_mut(), &provider_file, provider, &provider_hash)
        {
            artifact::assert_unchanged(file, id, bytes, h)?;
        }
        Ok(())
    };
    assert_payloads(&mut runtime_id, &mut provider_id)?;
    if !still_current() {
        return Err(fail("OpenCode connection replaced before writing plugin lease".into()));
    }
    let lease = leases.join(format!("{}.lease", uuid::Uuid::new_v4()));
    let installed = Installed {
        feature,
        sha256: hash.clone(),
        provider: provider_hash.clone(),
        entry,
        lease,
        shim_source: source.clone(),
        storage_id,
    };
    installed.check_presence(false)?;
    artifact::write_replacing(&installed.lease, lease_content.as_bytes())?;
    let published = (|| {
        if existing.as_deref() != Some(&source) {
            if !still_current() {
                return Err(fail("OpenCode connection replaced before writing plugin entry".into()));
            }
            assert_payloads(&mut runtime_id, &mut provider_id)?;
            artifact::write_replacing(&installed.entry, source.as_bytes())?;
        }
        if feature == "codenomad" {
            if !still_current() {
                return Err(fail("OpenCode connection replaced before retiring legacy plugin entries".into()));
            }
            retire_shims(paths, &RETIRED_FEATURES)?;
        }
        Ok(())
    })();
    if let Err(e) = published {
        if let Err(rem) = installed.check_presence(false).and_then(|()| fs::remove_file(&installed.lease))
            && rem.kind() != io::ErrorKind::NotFound
        {
            stranded.push(installed);
        }
        return Err(e);
    }
    Ok(installed)
}

pub fn ready_marker(lease: &Path) -> PathBuf {
    let mut name = lease.as_os_str().to_owned();
    name.push(".ready");
    name.into()
}

/// Lease release: the payloads stay for native carrier recovery and older copies.
/// Propagates any removal error other than `NotFound` so shutdown reports incomplete cleanup
/// (TS `desktop-plugin-installation.ts:165-174`).
pub fn dispose_checked(installed: &[Installed]) -> io::Result<()> {
    let mut first_err = None;
    for i in installed {
        if let Err(e) = i.check_presence(false) {
            if e.kind() != io::ErrorKind::NotFound {
                first_err.get_or_insert(e);
            }
            continue;
        }
        for path in [&i.lease, &ready_marker(&i.lease)] {
            if let Err(e) = crate::bench::checked_fixture_path(path).and_then(|path| fs::remove_file(path.as_ref()))
                && e.kind() != io::ErrorKind::NotFound
                && first_err.is_none()
            {
                first_err = Some(e);
            }
        }
    }
    match first_err {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

#[cfg(test)]
pub fn dispose(installed: &[Installed]) {
    let _ = dispose_checked(installed);
}

/// `lease-request.ts`: `{"version":1,"<field>":true}` while requested, else empty.
#[cfg(test)]
pub fn lease_request(field: &str, requested: bool) -> String {
    if requested { format!("{{\"version\":1,{}:true}}", json!(field)) } else { String::new() }
}

/// The default set: unified `codenomad` (gating memory/automation in its lease) and `missions`.
/// A comma list selects features explicitly.
pub fn selected() -> Result<Vec<&'static str>, String> {
    let Some(value) = crate::config::provision_plugins() else { return Ok(vec![]) };
    if value == "1" {
        return Ok(FEATURES.to_vec());
    }
    let mut chosen: Vec<&'static str> = Vec::new();
    for name in value.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let feature = FEATURES.iter().copied().find(|f| *f == name).ok_or(format!("Unknown bundled plugin: {name}"))?;
        if !chosen.contains(&feature) {
            chosen.push(feature);
        }
    }
    chosen.sort_by_key(|f| FEATURES.iter().position(|x| x == f));
    Ok(chosen)
}

fn assets() -> io::Result<PathBuf> {
    if let Some(dir) = crate::config::plugin_assets() {
        return Ok(dir.into());
    }
    let exe = env::current_exe()?;
    let folder = exe.parent().ok_or_else(|| io::Error::other("binary has no folder"))?;
    Ok(plugin_folder(folder))
}

/// Candidate bundled plugin payload folders for a binary in `folder`, in priority order.
/// Inside a macOS `<App>.app/Contents/MacOS` bundle, `../Resources/plugins` precedes
/// `dist/plugins/` and `plugins/` beside the binary.
fn plugin_folder_candidates(folder: &Path) -> Vec<PathBuf> {
    let mut candidates = Vec::with_capacity(3);
    if let Some(resources) = crate::host::macos_bundle_resources_dir(folder) {
        candidates.push(resources.join("plugins"));
    }
    candidates.push(folder.join("dist").join("plugins"));
    candidates.push(folder.join("plugins"));
    candidates
}

/// Bundled plugin payload folder: `../Resources/plugins` in a macOS `.app` bundle, else a packaged
/// TypeScript build's `dist/plugins/`, else `plugins/` beside the executable.
fn plugin_folder(folder: &Path) -> PathBuf {
    let candidates = plugin_folder_candidates(folder);
    candidates.iter().find(|dir| dir.is_dir()).cloned().unwrap_or_else(|| {
        crate::host::macos_bundle_resources_dir(folder)
            .map_or_else(|| folder.join("plugins"), |resources| resources.join("plugins"))
    })
}

pub fn payloads(feature: &str) -> io::Result<(Vec<u8>, Option<Vec<u8>>)> {
    let root = assets()?;
    let read = |dir: &str, name: &str| {
        artifact::read_bounded(&root.join(dir).join(name), MAX_BUNDLE)?
            .ok_or_else(|| io::Error::other(format!("Bundled plugin payload missing: {dir}/{name}")))
    };
    let provider = if feature == "missions" {
        match fs::symlink_metadata(root.join("missions").join("provider.mjs")) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
            Ok(_) => Some(read("missions", "provider.mjs")?),
        }
    } else {
        None
    };
    Ok((read("codenomad", "plugin.mjs")?, provider))
}

/// `resolveDesktopPluginPaths` on the current connection: `config.get` only.
pub async fn discovery(app: &Shared) -> Result<Paths, String> {
    let endpoint = app.native.endpoint().ok_or_else(|| {
        "Cannot provision bundled plugins without the connected daemon's discovery directory (unreachable)".to_owned()
    })?;
    discovery_at(app, &endpoint).await
}

/// `resolveDesktopPluginPaths` against a specific captured endpoint.
pub async fn discovery_at(app: &Shared, endpoint: &crate::opencode::Endpoint) -> Result<Paths, String> {
    let failed =
        |e: &str| format!("Cannot provision bundled plugins without the connected daemon's discovery directory ({e})");
    let directory =
        crate::opencode::global_config_directory(app, endpoint).await.map_err(|err| failed(err.detail()))?;
    let paths = namespace(&directory)?;
    crate::bench::checked_fixture_path(&paths.config).map_err(|err| err.to_string())?;
    crate::bench::checked_fixture_path(&paths.data).map_err(|err| err.to_string())?;
    if let Some(root) = crate::config::plugin_profile_root() {
        let root = dunce::canonicalize(root).map_err(|_| "Plugin profile root is unavailable".to_owned())?;
        let config = dunce::canonicalize(&paths.config).unwrap_or_else(|_| paths.config.clone());
        if !within(&config, &root) {
            return Err("Connected OpenCode discovery directory is outside CNRS_PLUGIN_PROFILE_ROOT".into());
        }
    }
    Ok(paths)
}

#[cfg(test)]
#[path = "provision_tests.rs"]
mod tests;
