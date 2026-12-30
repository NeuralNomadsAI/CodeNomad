//! The UI on the local listener (`setupStaticUi`, `setupDevProxy`): the built bundle (`--ui-dir`,
//! else `../Resources/public` in a macOS `.app` bundle or `public/` beside the executable) with the
//! single-page fallback, or a development server.
use std::{
    io::{self, Read, Seek},
    path::{Path, PathBuf},
    sync::LazyLock,
};

use axum::{
    body::Body,
    extract::Request,
    http::{HeaderMap, HeaderValue, Method, StatusCode as Status, header},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::{io::AsyncReadExt, sync::Semaphore};

#[cfg(test)]
mod tests;

pub enum Source {
    Dev(reqwest::Url),
    /// The bundle folder and how it was chosen: `override`, `bundled` or `missing`.
    Dir(PathBuf, &'static str),
    /// The positional launch: no UI, unmatched paths stay unavailable.
    Absent,
}

#[derive(Clone)]
pub enum RemoteBundle {
    Rune(PathBuf),
    Solid(PathBuf),
}

impl Source {
    pub fn bundled() -> Self {
        let dir =
            std::env::current_exe().ok().and_then(|exe| exe.parent().map(resolve_bundled_dir)).unwrap_or_default();
        let kind = if dir.join("index.html").is_file() { "bundled" } else { "missing" };
        Self::Dir(dir, kind)
    }
    /// `serverMeta.ui`.
    pub fn meta(&self) -> Value {
        match self {
            Self::Dev(_) => json!({"source": "dev-proxy"}),
            Self::Absent => json!({"source": "missing"}),
            Self::Dir(dir, kind) => {
                let file: Value = std::fs::read(dir.join("ui-version.json"))
                    .ok()
                    .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                    .unwrap_or_default();
                let mut meta = json!({"source": kind});
                if let Some(version) = file.get("uiVersion").or(file.get("version")).and_then(Value::as_str) {
                    meta["version"] = json!(version);
                }
                meta
            }
        }
    }

    pub fn remote_bundle(&self) -> Option<RemoteBundle> {
        let Self::Dir(dir, _) = self else { return None };
        if !dir.join("index.html").is_file() {
            return None;
        }
        let wasm = dir.join("app_bg.wasm").is_file() || dir.join("app_bg.wasm.br").is_file();
        match (dir.join("boot.js").is_file(), wasm) {
            (true, true) => Some(RemoteBundle::Rune(dir.clone())),
            (false, false) => Some(RemoteBundle::Solid(dir.clone())),
            _ => None,
        }
    }
}

impl RemoteBundle {
    pub fn path<'a>(&self, method: &Method, path: &'a str) -> Option<&'a str> {
        if matches!(self, Self::Rune(_)) {
            return rune_asset_path(method, path);
        }
        if !matches!(*method, Method::GET | Method::HEAD) {
            return None;
        }
        if path == "/" {
            return Some("/index.html");
        }
        let decoded = percent_encoding::percent_decode_str(path).decode_utf8().ok()?;
        let root = decoded.strip_prefix('/')?.split('/').next()?;
        if matches!(root, "api" | "workspaces" | "auth" | "sidecars" | "previews" | "login" | "remote-pair") {
            return None;
        }
        (!root.starts_with('.')).then_some(path)
    }

    pub fn public(&self, path: &str) -> bool {
        matches!(self, Self::Solid(_))
            && percent_encoding::percent_decode_str(path).decode_utf8().is_ok_and(|path| {
                !is_html_path(&path)
                    && Path::new(path.as_ref())
                        .extension()
                        .and_then(|ext| ext.to_str())
                        .is_some_and(|ext| ext.bytes().all(|byte| byte.is_ascii_alphanumeric()))
            })
    }

    pub async fn serve(&self, req: Request, path: &str) -> Response {
        let dir = match self {
            Self::Rune(dir) | Self::Solid(dir) => dir,
        };
        let response = asset(dir, req.method(), path, req.headers()).await;
        let mut response = match response {
            Some(response) => response,
            None if matches!(self, Self::Solid(_))
                && path != "/index.html"
                && req.extensions().get::<crate::auth_types::Principal>().is_some() =>
            {
                asset(dir, req.method(), "/index.html", req.headers())
                    .await
                    .unwrap_or_else(|| Status::NOT_FOUND.into_response())
            }
            None => Status::NOT_FOUND.into_response(),
        };
        if matches!(self, Self::Rune(_)) {
            response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-cache"));
        }
        response
    }
}

/// Unlisted Rune files are missing assets, even when present on disk.
pub fn remote_fallback(rune_ui: bool, req: Request) -> Response {
    let path = req.uri().path().trim_start_matches('/');
    if rune_ui
        && matches!(*req.method(), Method::GET | Method::HEAD)
        && (!path.contains('/') || path.starts_with("snippets/"))
        && Path::new(path).extension().is_some()
    {
        return (Status::NOT_FOUND, [(header::CACHE_CONTROL, "private, no-cache")]).into_response();
    }
    crate::unavailable()
}

/// The Rune bundle entry and its runtime assets; never the local SPA fallback.
pub fn rune_asset_path<'a>(method: &Method, path: &'a str) -> Option<&'a str> {
    if !matches!(*method, Method::GET | Method::HEAD) {
        return None;
    }
    match path {
        "/" => Some("/index.html"),
        "/app.js"
        | "/app_bg.wasm"
        | "/highlights.wasm"
        | "/mermaid.wasm"
        | "/boot.js"
        | "/push-sw.js"
        | "/manifest.webmanifest"
        | "/favicon.png"
        | "/favicon-unread.png"
        | "/icon-192.png"
        | "/icon-512.png"
        | "/shell.css"
        | "/theme.css"
        | "/Inter-Medium.ttf"
        | "/Inter-Regular.ttf"
        | "/Inter-SemiBold.ttf" => Some(path),
        _ if path.starts_with("/snippets/") && path.ends_with(".js") => Some(path),
        _ => None,
    }
}

#[cfg(test)]
#[test]
fn paired_rune_serves_only_known_icons_and_wasm_modules() {
    for path in [
        "/favicon.png",
        "/favicon-unread.png",
        "/icon-192.png",
        "/icon-512.png",
        "/push-sw.js",
        "/manifest.webmanifest",
        "/app_bg.wasm",
        "/highlights.wasm",
        "/mermaid.wasm",
    ] {
        assert_eq!(rune_asset_path(&Method::GET, path), Some(path));
        assert_eq!(rune_asset_path(&Method::HEAD, path), Some(path));
        assert_eq!(rune_asset_path(&Method::POST, path), None);
    }
    assert_eq!(rune_asset_path(&Method::GET, "/another.png"), None);
    assert_eq!(rune_asset_path(&Method::GET, "/another.wasm"), None);
    assert_eq!(rune_asset_path(&Method::GET, "/sw.js"), None);
}

pub(crate) async fn rune_pair_page(dir: &PathBuf, method: Method) -> Option<Response> {
    asset(dir, &method, "/remote-pair.html", &HeaderMap::new()).await
}

/// Paths no route matched: API paths stay unavailable, everything else is the UI.
pub async fn serve(source: &Source, req: Request) -> Response {
    let path = req.uri().path();
    if path == "/api" || path.starts_with("/api/") || path.starts_with("/workspaces/") {
        return crate::unavailable();
    }
    match source {
        Source::Absent => crate::unavailable(),
        Source::Dev(base) => proxy(base, req).await,
        Source::Dir(dir, _) => {
            let (head, _) = req.into_parts();
            let path = if head.uri.path() == "/" { "/index.html" } else { head.uri.path() };
            let signed_in = head.extensions.get::<crate::auth_types::Principal>().is_some();
            if let Some(response) = asset(dir, &head.method, path, &head.headers).await {
                if !signed_in
                    && response
                        .headers()
                        .get(header::CONTENT_TYPE)
                        .is_some_and(|mime| mime == "text/html; charset=utf-8")
                {
                    return crate::auth_types::found("/login");
                }
                return response;
            }
            if !signed_in {
                return (
                    Status::NOT_FOUND,
                    [(header::CACHE_CONTROL, "no-store")],
                    axum::Json(json!({"message": "Not Found"})),
                )
                    .into_response();
            }
            if path != "/index.html"
                && let Some(response) = asset(dir, &head.method, "/index.html", &head.headers).await
            {
                return response;
            }
            (Status::NOT_FOUND, axum::Json(json!({"message": "UI bundle missing"}))).into_response()
        }
    }
}

pub(crate) fn is_html_path(path: &str) -> bool {
    let mut path = path.trim_end_matches(['/', '.', ' ']);
    while let Some((stem, extension)) = path.rsplit_once('.') {
        if extension.eq_ignore_ascii_case("html") || extension.eq_ignore_ascii_case("htm") {
            return true;
        }
        if extension.eq_ignore_ascii_case("br")
            || extension.eq_ignore_ascii_case("gz")
            || extension.eq_ignore_ascii_case("deflate")
        {
            path = stem;
        } else {
            break;
        }
    }
    false
}

/// A regular file of the bundle for GET and HEAD, never a dotfile or a path leaving the folder.
async fn asset(dir: &Path, method: &Method, path: &str, request_headers: &HeaderMap) -> Option<Response> {
    if !matches!(*method, Method::GET | Method::HEAD) {
        return None;
    }
    let decoded = percent_encoding::percent_decode_str(path).decode_utf8().ok()?;
    let root = dunce::canonicalize(dir).ok()?;
    let mut file = root.clone();
    for part in decoded.split('/').filter(|p| !p.is_empty()) {
        if part.starts_with('.') || part.contains(['\\', ':', '\0']) {
            return None;
        }
        file.push(part);
    }
    let extension = file
        .extension()
        .map(std::ffi::OsStr::to_os_string)
        .or_else(|| {
            let original = dunce::canonicalize(&file).ok()?;
            if !original.starts_with(&root) {
                return None;
            }
            original.extension().map(std::ffi::OsStr::to_os_string)
        })
        .and_then(|extension| extension.into_string().ok())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let (codings, identity) = accepted(request_headers);
    let app_wasm = file == root.join("app_bg.wasm");
    let sources = codings.into_iter().flatten().map(|coding| (Some(coding), false)).chain([(None, false)]);
    let mut unavailable = false;
    for (coding, decode) in sources.chain(app_wasm.then_some((None, true))) {
        let mut candidate = file.as_os_str().to_owned();
        candidate.push(if decode { ".br" } else { coding.map_or("", |(_, suffix)| suffix) });
        let Ok(real) = dunce::canonicalize(PathBuf::from(candidate)) else { continue };
        if !real.starts_with(&root) {
            continue;
        }
        if !tokio::fs::metadata(&real).await.is_ok_and(|meta| meta.is_file()) {
            continue;
        }
        let opened = match tokio::fs::File::open(&real).await {
            Ok(opened) => opened,
            Err(error) => {
                unavailable |= error.kind() != io::ErrorKind::NotFound;
                continue;
            }
        };
        let Ok(meta) = opened.metadata().await else { continue };
        if !meta.is_file() {
            continue;
        }
        let length = if decode {
            let Some(length) = packed_wasm_length(&root, meta.len()).await else { continue };
            length
        } else {
            meta.len()
        };
        if coding.is_none() && !identity {
            return Some((Status::NOT_ACCEPTABLE, [(header::VARY, "Origin, Accept-Encoding")]).into_response());
        }
        let variant = if decode { "decoded-br" } else { coding.map_or("identity", |(name, _)| name) };
        let Some((opened, digest)) = asset_digest(opened, meta.len()).await else {
            unavailable = true;
            continue;
        };
        let etag = format!("W/\"{variant}-{length:x}-{digest}\"");
        let date = jiff::Timestamp::try_from(meta.modified().ok()?).ok()?;
        let no_cache = request_headers
            .get_all(header::CACHE_CONTROL)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(','))
            .any(|directive| directive.trim().eq_ignore_ascii_case("no-cache"));
        // Bundle replacements can preserve timestamps, so a date alone cannot validate a cached asset.
        let unchanged = request_headers
            .get_all(header::IF_NONE_MATCH)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|value| value.split(',').map(str::trim))
            .any(|tag| tag == "*" || tag.trim_start_matches("W/") == &etag[2..]);
        let mut response = if !no_cache && unchanged {
            Status::NOT_MODIFIED.into_response()
        } else {
            let body = if *method == Method::HEAD {
                Body::empty()
            } else if decode {
                let Some(body) = packed_wasm_body(opened).await else {
                    return Some(asset_unavailable());
                };
                body
            } else {
                Body::from_stream(tokio_util::io::ReaderStream::new(opened))
            };
            ([(header::CONTENT_LENGTH, length.to_string())], body).into_response()
        };
        let headers = response.headers_mut();
        if let Some((encoding, _)) = coding {
            headers.insert(header::CONTENT_ENCODING, HeaderValue::from_static(encoding));
        }
        headers.insert(header::VARY, HeaderValue::from_static("Origin, Accept-Encoding"));
        headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type(&extension)));
        headers.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static(
                if is_html_path(&decoded)
                    || real.to_str().is_some_and(is_html_path)
                    || matches!(extension.as_str(), "html" | "htm")
                {
                    "no-store"
                } else {
                    "public, max-age=0"
                },
            ),
        );
        let date = date.strftime("%a, %d %b %Y %H:%M:%S GMT").to_string();
        headers.insert(header::LAST_MODIFIED, HeaderValue::from_str(&date).ok()?);
        headers.insert(header::ETAG, HeaderValue::from_str(&etag).ok()?);
        return Some(response);
    }
    unavailable.then(asset_unavailable)
}

fn asset_unavailable() -> Response {
    (Status::SERVICE_UNAVAILABLE, [(header::RETRY_AFTER, "1"), (header::VARY, "Origin, Accept-Encoding")])
        .into_response()
}

/// Hash the stored bytes, including for decoded WASM, then stream from the same handle.
async fn asset_digest(opened: tokio::fs::File, size: u64) -> Option<(tokio::fs::File, String)> {
    let mut file = opened.into_std().await;
    tokio::task::spawn_blocking(move || {
        let mut hash = Sha256::new();
        let mut input = file.by_ref().take(size.saturating_add(1));
        if io::copy(&mut input, &mut hash).ok()? != size {
            return None;
        }
        file.rewind().ok()?;
        Some((tokio::fs::File::from_std(file), format!("{:x}", hash.finalize())))
    })
    .await
    .ok()?
}

async fn packed_wasm_body(opened: tokio::fs::File) -> Option<Body> {
    // Keep decode work off the server's event loop and cap the number of active Brotli windows.
    static DECODERS: Semaphore = Semaphore::const_new(4);
    const CHUNK_BYTES: usize = 64 * 1024;
    let permit = DECODERS.try_acquire().ok()?;
    let mut decoder = Box::new(brotli_decompressor::Decompressor::new(opened.into_std().await, CHUNK_BYTES));
    decoder.set_parameter(brotli_decompressor::BrotliDecoderParameter::BROTLI_DECODER_PARAM_LARGE_WINDOW, 0);
    let chunks = futures_util::stream::try_unfold((decoder, permit), |(mut decoder, permit)| async move {
        tokio::task::spawn_blocking(move || {
            let mut chunk = vec![0; CHUNK_BYTES];
            let count = decoder.read(&mut chunk)?;
            chunk.truncate(count);
            Ok::<_, io::Error>((count != 0).then_some((bytes::Bytes::from(chunk), (decoder, permit))))
        })
        .await
        .map_err(io::Error::other)?
    });
    Some(Body::from_stream(chunks))
}

/// Read the identity length for a release that stores only the precompressed module.
async fn packed_wasm_length(root: &Path, compressed_length: u64) -> Option<u64> {
    let path = dunce::canonicalize(root.join("bundle-manifest.json")).ok()?;
    if !path.starts_with(root) || !tokio::fs::metadata(&path).await.is_ok_and(|meta| meta.is_file()) {
        return None;
    }
    let file = tokio::fs::File::open(path).await.ok()?;
    if !file.metadata().await.ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(64 * 1024 + 1).read_to_end(&mut bytes).await.ok()?;
    if bytes.len() > 64 * 1024 {
        return None;
    }
    let manifest: Value = serde_json::from_slice(&bytes).ok()?;
    if manifest["wasmStorage"] != "brotli" {
        return None;
    }
    let wasm = manifest["files"].as_array()?.iter().find(|row| row["file"] == "app_bg.wasm")?;
    let raw = wasm["raw"].as_u64()?;
    (raw > compressed_length && wasm["brotli"].as_u64()? == compressed_length).then_some(raw)
}

/// Candidate `public/` directories for a server executable in `exe_dir`, in priority order.
/// Inside a macOS `<App>.app/Contents/MacOS` bundle, `../Resources/public` precedes `public/`
/// beside the binary so non-Mach-O files stay out of `Contents/MacOS/`.
fn bundled_dir_candidates(exe_dir: &Path) -> Vec<PathBuf> {
    let mut candidates = Vec::with_capacity(2);
    if let Some(resources) = super::macos_bundle_resources_dir(exe_dir) {
        candidates.push(resources.join("public"));
    }
    candidates.push(exe_dir.join("public"));
    candidates
}

fn resolve_bundled_dir(exe_dir: &Path) -> PathBuf {
    let candidates = bundled_dir_candidates(exe_dir);
    candidates
        .iter()
        .find(|dir| dir.join("index.html").is_file())
        .cloned()
        .unwrap_or_else(|| candidates.into_iter().next().unwrap_or_default())
}

#[cfg(test)]
#[tokio::test]
async fn dropping_a_wasm_body_releases_decode_capacity() {
    let open = || tokio::fs::File::open(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"));
    let mut bodies = Vec::new();
    for _ in 0..4 {
        bodies.push(packed_wasm_body(open().await.unwrap()).await.unwrap());
    }
    assert!(packed_wasm_body(open().await.unwrap()).await.is_none());
    drop(bodies.pop());
    assert!(packed_wasm_body(open().await.unwrap()).await.is_some());
}

#[cfg(test)]
#[test]
fn macos_bundle_public_resolves_from_resources_with_exe_dir_fallback() {
    let root = crate::shared::test_dir("ui-macos-bundle");
    let app = root.join("CodeNomad Rune.app");
    let macos = app.join("Contents").join("MacOS");
    let resources_public = app.join("Contents").join("Resources").join("public");
    let macos_public = macos.join("public");
    std::fs::create_dir_all(&macos).unwrap();

    assert_eq!(bundled_dir_candidates(&macos), vec![resources_public.clone(), macos_public.clone()]);
    assert_eq!(resolve_bundled_dir(&macos), resources_public);

    // Fallback beside the binary still works when only Contents/MacOS/public exists.
    std::fs::create_dir_all(&macos_public).unwrap();
    std::fs::write(macos_public.join("index.html"), "<!doctype html>fallback").unwrap();
    assert_eq!(resolve_bundled_dir(&macos), macos_public);

    // Contents/Resources/public takes precedence once present.
    std::fs::create_dir_all(&resources_public).unwrap();
    std::fs::write(resources_public.join("index.html"), "<!doctype html>resources").unwrap();
    assert_eq!(resolve_bundled_dir(&macos), resources_public);

    // Non-bundle dev directory keeps only exe_dir/public.
    let dev = root.join("target").join("debug");
    std::fs::create_dir_all(&dev).unwrap();
    assert_eq!(bundled_dir_candidates(&dev), vec![dev.join("public")]);
    assert_eq!(resolve_bundled_dir(&dev), dev.join("public"));

    std::fs::remove_dir_all(&root).unwrap();
}

type Coding = (&'static str, &'static str);

fn accepted(headers: &HeaderMap) -> ([Option<Coding>; 3], bool) {
    let mut codings = [("br", ".br", None::<f32>), ("gzip", ".gz", None), ("deflate", ".deflate", None)];
    let (mut wildcard, mut identity) = (None::<f32>, None::<f32>);
    for header in headers.get_all(header::ACCEPT_ENCODING).iter().filter_map(|v| v.to_str().ok()) {
        for item in header.split(',') {
            let (name, quality) = item.split_once(';').map_or((item, 1.), |(name, param)| {
                let quality = param
                    .split_once('=')
                    .filter(|(key, _)| key.trim().eq_ignore_ascii_case("q"))
                    .and_then(|(_, value)| value.trim().parse::<f32>().ok())
                    .unwrap_or(0.);
                (name, quality)
            });
            let name = name.trim();
            let quality = if (0. ..=1.).contains(&quality) { quality } else { 0. };
            if name == "*" {
                wildcard = Some(wildcard.unwrap_or_default().max(quality));
            } else if name.eq_ignore_ascii_case("identity") {
                identity = Some(identity.unwrap_or_default().max(quality));
            } else if let Some((_, _, q)) = codings.iter_mut().find(|(coding, _, _)| coding.eq_ignore_ascii_case(name))
            {
                *q = Some(q.unwrap_or_default().max(quality));
            }
        }
    }
    let mut codings = codings.map(|(coding, suffix, q)| (coding, suffix, q.or(wildcard).unwrap_or_default()));
    codings.sort_by(|a, b| b.2.total_cmp(&a.2));
    (
        codings.map(|(coding, suffix, q)| (q > 0. && q >= identity.unwrap_or_default()).then_some((coding, suffix))),
        identity.or(wildcard).unwrap_or(1.) > 0.,
    )
}

fn content_type(extension: &str) -> &'static str {
    match extension {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "application/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json; charset=utf-8",
        "webmanifest" => "application/manifest+json",
        "txt" => "text/plain; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "wasm" => "application/wasm",
        _ => "application/octet-stream",
    }
}

static CLIENT: LazyLock<reqwest::Client> =
    LazyLock::new(|| reqwest::Client::builder().no_proxy().build().expect("static client"));

/// `proxyToDevServer`: method and headers (without `Host`), no request body; the dev server's answer.
async fn proxy(base: &reqwest::Url, req: Request) -> Response {
    let target = req.uri().path_and_query().map_or("/", |p| p.as_str());
    let Ok(url) = base.join(target) else {
        return (Status::BAD_GATEWAY, "UI dev server is unavailable").into_response();
    };
    let mut headers = req.headers().clone();
    headers.remove(header::HOST);
    let method = req.method().clone();
    let head = method == Method::HEAD;
    let upstream = async {
        let response = CLIENT.request(method, url).headers(headers).send().await?;
        let (status, headers) = (response.status(), response.headers().clone());
        Ok::<_, reqwest::Error>((status, headers, if head { Default::default() } else { response.bytes().await? }))
    };
    match upstream.await {
        Ok((status, upstream_headers, body)) => {
            let mut response = Response::new(Body::from(body));
            *response.status_mut() = status;
            for (name, value) in &upstream_headers {
                if ![header::TRANSFER_ENCODING, header::CONNECTION, header::CONTENT_LENGTH].contains(name) {
                    response.headers_mut().append(name, value.clone());
                }
            }
            response
        }
        Err(_) => (Status::BAD_GATEWAY, "UI dev server is unavailable").into_response(),
    }
}
