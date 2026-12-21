use super::*;
use std::{fs, time::SystemTime};

#[test]
fn remote_rune_unlisted_assets_are_not_found() {
    let status = |rune_ui, method: Method, path: &str| {
        let req = axum::http::Request::builder().method(method).uri(path).body(Body::empty()).unwrap();
        remote_fallback(rune_ui, req).status()
    };
    for method in [Method::GET, Method::HEAD] {
        for path in ["/app.d.ts", "/app_bg.wasm.br", "/snippets/module.js.map"] {
            assert_eq!(rune_asset_path(&method, path), None);
            assert_eq!(status(true, method.clone(), path), Status::NOT_FOUND, "{method} {path}");
        }
        for path in ["/api/unknown.json", "/workspaces/unknown.js", "/unknown"] {
            assert_eq!(status(true, method.clone(), path), Status::NOT_IMPLEMENTED);
        }
    }
    assert_eq!(status(true, Method::POST, "/app.d.ts"), Status::NOT_IMPLEMENTED);
    assert_eq!(status(false, Method::GET, "/app.d.ts"), Status::NOT_IMPLEMENTED);
}

#[cfg(windows)]
#[tokio::test]
async fn regression_web_cache_locked_variants_preserve_negotiation_and_missing_assets() {
    use std::os::windows::fs::OpenOptionsExt;

    let root = crate::shared::test_dir("web-cache-exclusive");
    let source = Source::Dir(root.clone(), "override");
    let request = || {
        axum::http::Request::builder()
            .uri("/app.js")
            .header(header::ACCEPT_ENCODING, "br")
            .extension(crate::auth::Principal(Default::default()))
            .body(Body::empty())
            .unwrap()
    };
    fs::write(root.join("index.html"), "<title>SPA</title>").unwrap();
    let missing = serve(&source, request()).await;
    assert_eq!(missing.status(), Status::OK);
    assert_eq!(missing.headers()[header::CONTENT_TYPE], "text/html; charset=utf-8");
    drop(missing);

    let packed = root.join("app.js.br");
    let plain = root.join("app.js");
    fs::write(&packed, "locked").unwrap();
    for deny_open in [true, false] {
        let _lock = if deny_open {
            fs::File::options().read(true).share_mode(0).open(&packed).unwrap()
        } else {
            let file = fs::File::open(&packed).unwrap();
            file.try_lock().unwrap();
            file
        };
        let unavailable = serve(&source, request()).await;
        assert_eq!(unavailable.status(), Status::SERVICE_UNAVAILABLE);
        assert_eq!(unavailable.headers()[header::RETRY_AFTER], "1");

        fs::write(&plain, "var a=1;").unwrap();
        let identity = serve(&source, request()).await;
        assert_eq!(identity.status(), Status::OK);
        assert!(!identity.headers().contains_key(header::CONTENT_ENCODING));
        assert_eq!(axum::body::to_bytes(identity.into_body(), 8).await.unwrap(), "var a=1;");
        fs::remove_file(&plain).unwrap();
    }
    fs::remove_dir_all(root).unwrap();
}

#[cfg(windows)]
#[tokio::test]
async fn regression_web_cache_locked_asset_does_not_serve_the_spa() {
    let root = crate::shared::test_dir("web-cache-locked");
    fs::write(root.join("index.html"), "<title>SPA</title>").unwrap();
    let path = root.join("app.js");
    fs::write(&path, "var a=1;").unwrap();
    // Windows permits a second open but rejects reads through it while the file is locked.
    let lock = fs::File::open(&path).unwrap();
    lock.try_lock().unwrap();
    let request = axum::http::Request::builder()
        .uri("/app.js")
        .extension(crate::auth::Principal(Default::default()))
        .body(Body::empty())
        .unwrap();
    let response = serve(&Source::Dir(root.clone(), "override"), request).await;
    drop(lock);
    fs::remove_dir_all(root).unwrap();
    assert_eq!(response.status(), Status::SERVICE_UNAVAILABLE);
    assert_eq!(response.headers()[header::RETRY_AFTER], "1");
}

#[tokio::test]
async fn regression_web_cache() {
    let root = crate::shared::test_dir("web-cache");
    let path = root.join("app.js");
    let modified = SystemTime::now();
    let replace = |bytes| {
        fs::write(&path, bytes).unwrap();
        fs::File::options().write(true).open(&path).unwrap().set_modified(modified).unwrap();
    };
    replace(b"var a=1;");
    let first = asset(&root, &Method::GET, "/app.js", &HeaderMap::new()).await.unwrap();
    let old_tag = first.headers()[header::ETAG].clone();
    let date = first.headers()[header::LAST_MODIFIED].clone();
    drop(first);
    let mut headers = HeaderMap::new();
    for tag in [old_tag.clone(), HeaderValue::from_static("*")] {
        headers.insert(header::IF_NONE_MATCH, tag);
        let cached = asset(&root, &Method::GET, "/app.js", &headers).await.unwrap();
        assert_eq!(cached.status(), Status::NOT_MODIFIED);
        assert_eq!(cached.headers()[header::ETAG], old_tag);
    }
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    assert_eq!(asset(&root, &Method::GET, "/app.js", &headers).await.unwrap().status(), Status::OK);

    replace(b"var a=2;");
    for method in [Method::GET, Method::HEAD] {
        for (name, value) in [(header::IF_NONE_MATCH, &old_tag), (header::IF_MODIFIED_SINCE, &date)] {
            let mut headers = HeaderMap::new();
            headers.insert(name, value.clone());
            let response = asset(&root, &method, "/app.js", &headers).await.unwrap();
            assert_eq!(response.status(), Status::OK);
            assert_eq!(response.headers()[header::LAST_MODIFIED], date);
            assert_ne!(response.headers()[header::ETAG], old_tag);
            assert_eq!(response.headers()[header::VARY], "Origin, Accept-Encoding");
            let body = axum::body::to_bytes(response.into_body(), 8).await.unwrap();
            let expected: &[u8] = if method == Method::HEAD { b"" } else { b"var a=2;" };
            assert_eq!(body.as_ref(), expected);
        }
    }
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn rune_pwa_assets_serve_expected_content_types_and_revalidate() {
    let root = crate::shared::test_dir("rune-pwa-assets");
    fs::write(root.join("push-sw.js"), b"self.addEventListener('push', () => {});").unwrap();
    fs::write(root.join("manifest.webmanifest"), b"{\"name\":\"CodeNomad\"}").unwrap();
    fs::write(root.join("icon-192.png"), b"\x89PNG\r\n\x1a\n").unwrap();
    fs::write(root.join("icon-512.png"), b"\x89PNG\r\n\x1a\n").unwrap();
    let bundle = RemoteBundle::Rune(root.clone());

    for (path, expected_ct) in [
        ("/push-sw.js", "application/javascript; charset=utf-8"),
        ("/manifest.webmanifest", "application/manifest+json"),
        ("/icon-192.png", "image/png"),
        ("/icon-512.png", "image/png"),
    ] {
        assert_eq!(bundle.path(&Method::GET, path), Some(path));
        let req = axum::http::Request::builder().method(Method::GET).uri(path).body(Body::empty()).unwrap();
        let response = bundle.serve(req, path).await;
        assert_eq!(response.status(), Status::OK, "{path}");
        assert_eq!(response.headers()[header::CONTENT_TYPE], expected_ct, "{path}");
        assert_eq!(response.headers()[header::CACHE_CONTROL], "private, no-cache", "{path}");
    }
    assert_eq!(bundle.path(&Method::GET, "/sw.js"), None);
    fs::remove_dir_all(root).unwrap();
}
