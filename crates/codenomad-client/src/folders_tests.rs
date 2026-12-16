use crate::folders::{CreatedFolder, Folder, Folders, parse, parse_created};
use serde_json::json;

fn folder(name: &str, path: &str) -> Folder {
    Folder {
        name: name.into(),
        path: path.into(),
    }
}

#[test]
fn an_unrestricted_server_lists_absolute_folders_with_a_parent_and_a_home() {
    let listing = parse(&json!({
        "entries": [
            {"name": "app", "path": "D:\\work\\app", "absolutePath": "D:\\work\\app", "type": "directory"},
            {"name": "notes.txt", "path": "D:\\work\\notes.txt", "type": "file", "size": 3},
        ],
        "metadata": {"scope": "unrestricted", "currentPath": "D:\\work", "rootPath": "D:\\", "homePath": "C:\\Users\\me",
            "displayPath": "D:\\work", "pathKind": "absolute", "parentPath": "D:\\"},
    }))
    .unwrap();
    assert_eq!(
        listing,
        Folders {
            current: "D:\\work".into(),
            absolute: Some("D:\\work".into()),
            parent: Some("D:\\".into()),
            home: Some("C:\\Users\\me".into()),
            folders: vec![folder("app", "D:\\work\\app")],
        },
        "files are left out"
    );
}

#[test]
fn a_restricted_server_lists_relative_folders_under_its_root() {
    let listing = parse(&json!({
        "entries": [{"name": "api", "path": "src/api", "absolutePath": "/srv/root/src/api", "type": "directory"}],
        "metadata": {"scope": "restricted", "currentPath": "src", "rootPath": "/srv/root", "homePath": "/srv/root",
            "displayPath": "/srv/root/src", "pathKind": "relative", "parentPath": "."},
    }))
    .unwrap();
    assert_eq!(listing.absolute.as_deref(), Some("/srv/root/src"));
    assert_eq!(
        listing.parent.as_deref(),
        Some("."),
        "what the server takes to list it"
    );
    assert_eq!(listing.home, None, "its root is all it serves");
    assert_eq!(listing.folders, [folder("api", "src/api")]);

    let root = parse(&json!({
        "entries": [],
        "metadata": {"scope": "restricted", "currentPath": ".", "rootPath": "D:\\served", "homePath": "D:\\served",
            "displayPath": "D:\\served", "pathKind": "relative"},
    }))
    .unwrap();
    assert_eq!(root.absolute.as_deref(), Some("D:\\served"));
    assert_eq!(root.parent, None);
}

#[test]
fn restricted_posix_root_with_a_literal_backslash_opens_the_displayed_folder() {
    let listing = parse(&json!({
        "entries": [],
        "metadata": {"scope": "restricted", "currentPath": "src", "rootPath": r"/srv/team\tools",
            "displayPath": r"/srv/team\tools/src", "pathKind": "relative", "parentPath": "."}
    }))
    .unwrap();
    assert_eq!(listing.absolute.as_deref(), Some(r"/srv/team\tools/src"));
}

#[test]
fn restricted_posix_folders_keep_literal_names_and_skip_rewritten_aliases() {
    let listing = parse(&json!({
        "entries": [
            {"name": r"a\b", "path": r"\src/a\b", "type": "directory"},
            {"name": r"c\d", "path": r"\src/c/d", "type": "directory"}
        ],
        "metadata": {"currentPath": r"\src", "rootPath": "/srv/", "pathKind": "relative"}
    }))
    .unwrap();
    assert_eq!(listing.absolute.as_deref(), Some(r"/srv/\src"));
    assert_eq!(listing.folders, [folder(r"a\b", r"\src/a\b")]);
}

#[test]
fn the_list_of_windows_drives_is_no_folder_to_open() {
    let drives = parse(&json!({
        "entries": [{"name": "C:", "path": "C:\\", "absolutePath": "C:\\", "type": "directory"}],
        "metadata": {"scope": "unrestricted", "currentPath": "__drives__", "rootPath": "D:\\", "homePath": "C:\\Users\\me",
            "displayPath": "Drives", "pathKind": "drives"},
    }))
    .unwrap();
    assert_eq!(drives.absolute, None);
    assert_eq!(drives.folders, [folder("C:", "C:\\")]);
}

#[test]
fn a_reply_without_its_metadata_or_with_too_many_folders_is_refused() {
    assert!(parse(&json!({"entries": []})).is_err());
    let entries: Vec<_> = (0..4097)
        .map(|i| json!({"name": i.to_string(), "path": format!("/{i}"), "type": "directory"}))
        .collect();
    assert!(
        parse(
            &json!({"entries": entries, "metadata": {"scope": "unrestricted", "currentPath": "/",
            "displayPath": "/", "pathKind": "absolute"}})
        )
        .is_err()
    );
}

#[test]
fn created_folder_parser_validates_path() {
    assert_eq!(
        parse_created(&json!({"path": "src/new", "absolutePath": "/srv/root/src/new"})).unwrap(),
        CreatedFolder {
            path: "src/new".into(),
            absolute_path: Some("/srv/root/src/new".into()),
        }
    );
    assert!(parse_created(&json!({"path": ""})).is_err());
    assert!(parse_created(&json!({"path": "bad\npath"})).is_err());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn create_folder_posts_payload_and_surfaces_server_errors() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let captured = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let captured_srv = captured.clone();
        let server = tokio::spawn(async move {
            let responses = [
                (
                    "201 Created",
                    "application/json",
                    r#"{"path":"/work/demo","absolutePath":"/work/demo"}"#,
                ),
                ("409 Conflict", "text/plain; charset=utf-8", "Folder already exists"),
                (
                    "500 Internal Server Error",
                    "application/json",
                    r#"{"message":"Invalid folder creation request"}"#,
                ),
            ];
            for (status, content_type, body) in responses {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut raw = Vec::new();
                let mut tmp = [0u8; 4096];
                let header_end = loop {
                    let n = stream.read(&mut tmp).await.unwrap();
                    raw.extend_from_slice(&tmp[..n]);
                    if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                        break pos + 4;
                    }
                };
                let head = String::from_utf8_lossy(&raw[..header_end]).into_owned();
                let content_len = head
                    .lines()
                    .find_map(|line| {
                        let (k, v) = line.split_once(':')?;
                        k.eq_ignore_ascii_case("content-length")
                            .then(|| v.trim().parse::<usize>().ok())
                            .flatten()
                    })
                    .unwrap_or(0);
                while raw.len() < header_end + content_len {
                    let n = stream.read(&mut tmp).await.unwrap();
                    if n == 0 {
                        break;
                    }
                    raw.extend_from_slice(&tmp[..n]);
                }
                let req_body = String::from_utf8_lossy(
                    &raw[header_end..header_end + content_len.min(raw.len() - header_end)],
                )
                .into_owned();
                captured_srv.lock().unwrap().push(req_body);
                let reply = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(reply.as_bytes()).await.unwrap();
            }
        });

        let backend = crate::backend::Backend::connect(&format!("http://{addr}"), "")
            .await
            .unwrap();
        let created = backend.create_folder(Some("/work"), "demo").await.unwrap();
        assert_eq!(created.path, "/work/demo");
        assert_eq!(created.absolute_path.as_deref(), Some("/work/demo"));

        let conflict = backend
            .create_folder(Some("/work"), "demo")
            .await
            .unwrap_err();
        assert_eq!(conflict.to_string(), "Folder already exists");

        let server_err = backend.create_folder(None, "bad").await.unwrap_err();
        assert_eq!(server_err.to_string(), "Invalid folder creation request");

        server.await.unwrap();
        let bodies = captured.lock().unwrap();
        let first: serde_json::Value = serde_json::from_str(&bodies[0]).unwrap();
        assert_eq!(first, json!({"parentPath": "/work", "name": "demo"}));
        let third: serde_json::Value = serde_json::from_str(&bodies[2]).unwrap();
        assert_eq!(third, json!({"name": "bad"}));
    });
}
