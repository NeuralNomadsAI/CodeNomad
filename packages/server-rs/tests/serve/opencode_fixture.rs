use super::*;
use serde_json::{Value, json};

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        for _ in 0..10 {
            match fs::remove_dir_all(&self.0) {
                Ok(()) => return,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
                Err(_) => std::thread::sleep(Duration::from_millis(25)),
            }
        }
    }
}

fn fixture_command(root: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_codenomad-rs"));
    #[cfg(windows)]
    command.creation_flags(0x0800_0000);
    command.env_clear();
    private_fixture_environment(&mut command, root);
    command
        .args([root.as_os_str(), root.join("identity.json").as_os_str(), "0".as_ref(), "fixture".as_ref()])
        .env("CNRS_FIXTURE_PASSWORD", "private-password")
        .env("CNRS_SERVER_PASSWORD", "fixture-only")
        .kill_on_drop(true);
    command
}

async fn fixture_login(client: &reqwest::Client, url: &str) -> String {
    let response = client
        .post(format!("{url}/api/auth/login"))
        .json(&json!({"username":"codenomad","password":"fixture-only"}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    response.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_owned()
}

#[cfg(unix)]
#[tokio::test]
async fn fixture_clone_child_does_not_inherit_tls_keys() {
    use std::os::unix::fs::PermissionsExt;

    let scratch = Scratch(scratch("fixture-clone-environment"));
    let root = &scratch.0;
    let tools = root.join("tools");
    fs::create_dir_all(&tools).unwrap();
    let git = tools.join("git");
    fs::write(
        &git,
        concat!(
            "#!/bin/sh\ncase \" $* \" in *' clone '*)\n",
            "printf '%s\\n' \"${GIT_SSL_KEY-unset}\" \"${GIT_SSL_CERT-unset}\" \"${HTTPS_PROXY-unset}\" ",
            "\"$GIT_CONFIG_NOSYSTEM\" > \"$HOME/clone-environment\" ;;\nesac\nexit 1\n",
        ),
    )
    .unwrap();
    fs::set_permissions(&git, fs::Permissions::from_mode(0o700)).unwrap();
    let (native, proof) = owned_mock(root, axum::Router::new()).await;
    let search = std::env::join_paths([tools.as_path(), Path::new("/usr/bin"), Path::new("/bin")]).unwrap();
    let mut server = fixture_command(root)
        .env("CNRS_FIXTURE_URL", native)
        .env("CNRS_FIXTURE_PROOF", proof)
        .env("CNRS_FIXTURE_STDIN_STOP", "1")
        .env("CNRS_FIXTURE_TOOL_DIRS", &tools)
        .env("PATH", search)
        .env("GIT_SSL_KEY", "/nonexistent-fixture-key")
        .env("GIT_SSL_CERT", "/nonexistent-fixture-cert")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(server.stdout.take().unwrap()).lines();
    let url = timeout(Duration::from_secs(10), lines.next_line()).await.unwrap().unwrap().unwrap();
    let client = client();
    let cookie = fixture_login(&client, &url).await;
    let response = client
        .post(format!("{url}/api/workspaces/clone"))
        .header("cookie", cookie)
        .json(&json!({
            "repositoryUrl":"https://127.0.0.1:9/repository","destinationPath":root.join("clone"),
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 409);
    assert_eq!(fs::read_to_string(root.join("profile/clone-environment")).unwrap(), "unset\nunset\nunset\n1\n");
    server.stdin.take().unwrap().write_all(b"shutdown\n").await.unwrap();
    assert!(timeout(Duration::from_secs(30), server.wait()).await.unwrap().unwrap().success());
}

#[tokio::test]
async fn fixture_refuses_proxy_variables_before_startup() {
    let scratch = Scratch(scratch("fixture-proxy"));
    let root = &scratch.0;
    for key in ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "http_proxy", "https_proxy", "all_proxy"] {
        let output = timeout(
            Duration::from_secs(10),
            fixture_command(root)
                .env("CNRS_FIXTURE_URL", "http://127.0.0.1:9/")
                .env(key, "http://dummy:fixture-secret@127.0.0.1:9")
                .output(),
        )
        .await
        .unwrap()
        .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success() && output.stdout.is_empty(), "{key}: {stderr}");
        assert!(stderr.contains("Fixture must not inherit proxy variable"), "{key}: {stderr}");
        assert!(!stderr.contains("fixture-secret"));
        assert!(!root.join("identity.data").exists());
    }
}

#[cfg(unix)]
#[tokio::test]
async fn fixture_project_memory_keeps_its_git_environment_beneath_another_repository() {
    use std::os::unix::fs::PermissionsExt;

    let scratch = Scratch(scratch("fixture-memory-git"));
    let parent = &scratch.0;
    let root = parent.join("fixture");
    let tools = root.join("tools");
    fs::create_dir_all(&tools).unwrap();
    assert!(
        std::process::Command::new("/usr/bin/git")
            .env_clear()
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .current_dir(parent)
            .args(["init", "--quiet", "--template="])
            .status()
            .unwrap()
            .success()
    );
    let git = tools.join("git");
    fs::write(
        &git,
        concat!(
            "#!/bin/sh\ncase \" $* \" in\n",
            "*' -C '*) if [ \"$2\" = \"$(dirname \"$(dirname \"$HOME\")\")\" ]; then touch \"$HOME/foreign-git\"; fi ;;\nesac\n",
            "case \" $* \" in\n",
            "*' --git-common-dir '*) printf '%s\\n' \"${GIT_CEILING_DIRECTORIES-unset}\" ",
            "\"${GIT_CONFIG_GLOBAL-unset}\" \"${GIT_CONFIG_NOSYSTEM-unset}\" > \"$HOME/memory-git-env\" ;;\n",
            "*' remote '*) touch \"$HOME/read-ancestor-remote\" ;;\nesac\nexec /usr/bin/git \"$@\"\n",
        ),
    )
    .unwrap();
    fs::set_permissions(&git, fs::Permissions::from_mode(0o700)).unwrap();
    let project = root.clone();
    let stub = axum::Router::new()
        .route("/api/location", axum::routing::get(move || async move { axum::Json(json!({"directory":project})) }));
    let (native, proof) = owned_mock(&root, stub).await;
    let search = std::env::join_paths([tools.as_path(), Path::new("/usr/bin"), Path::new("/bin")]).unwrap();
    let mut server = fixture_command(&root)
        .env("CNRS_FIXTURE_URL", native)
        .env("CNRS_FIXTURE_PROOF", proof)
        .env("CNRS_FIXTURE_STDIN_STOP", "1")
        .env("CNRS_FIXTURE_TOOL_DIRS", &tools)
        .env("PATH", search)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(server.stdout.take().unwrap()).lines();
    let url = timeout(Duration::from_secs(10), lines.next_line()).await.unwrap().unwrap().unwrap();
    let client = client();
    let cookie = fixture_login(&client, &url).await;
    let workspace: Value = client
        .post(format!("{url}/api/workspaces"))
        .header("cookie", &cookie)
        .json(&json!({"path":root}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let response: Value = client
        .post(format!("{url}/api/memory"))
        .header("cookie", cookie)
        .json(&json!({
            "operation":{"action":"list","scope":"project"},
            "context":{"workspaceId":workspace["id"], "directory":root}
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(response["scopeKey"].is_string(), "{response}");
    let home = root.join("profile");
    assert_eq!(
        fs::read_to_string(home.join("memory-git-env")).unwrap(),
        format!("{}\n{}\n1\n", parent.display(), root.join(".fixture-gitconfig").display())
    );
    assert!(!home.join("read-ancestor-remote").exists());
    let response = client
        .get(format!("{url}/api/workspaces/{}/pending-requests", workspace["id"].as_str().unwrap()))
        .header("cookie", fixture_login(&client, &url).await)
        .query(&[("directories", parent), ("optionalDirectories", parent)])
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 403);
    assert!(response.text().await.unwrap().contains("outside the private fixture root"));
    assert!(!home.join("foreign-git").exists());
    server.stdin.take().unwrap().write_all(b"shutdown\n").await.unwrap();
    assert!(timeout(Duration::from_secs(30), server.wait()).await.unwrap().unwrap().success());
}

#[tokio::test]
async fn fixture_config_routes_refuse_a_daemon_directory_outside_the_private_root() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let scratch = Scratch(scratch("fixture-reported-config"));
    let parent = &scratch.0;
    let root = parent.join("fixture");
    let foreign = parent.join("foreign");
    let private = root.join("native-config");
    for directory in [&foreign, &private] {
        fs::create_dir_all(directory).unwrap();
        fs::write(directory.join("opencode.json"), "{}\n").unwrap();
    }
    let switched = Arc::new(AtomicBool::new(false));
    let report = switched.clone();
    let project = root.clone();
    let foreign_dir = foreign.clone();
    let private_dir = private.clone();
    let stub = axum::Router::new()
        .route("/api/location", axum::routing::get(move || async move { axum::Json(json!({"directory":project})) }))
        .route("/api/plugin", axum::routing::get(|| async { axum::Json(json!({"data":[]})) }))
        .route(
            "/api/config",
            axum::routing::get(move || async move {
                let directory = if report.load(Ordering::Relaxed) { private_dir } else { foreign_dir };
                axum::Json(json!([{"type":"directory","path":directory}]))
            }),
        );
    let (native, proof) = owned_mock(&root, stub).await;
    let mut server = fixture_command(&root)
        .env("CNRS_FIXTURE_URL", native)
        .env("CNRS_FIXTURE_PROOF", proof)
        .env("CNRS_FIXTURE_STDIN_STOP", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(server.stdout.take().unwrap()).lines();
    let url = timeout(Duration::from_secs(10), lines.next_line()).await.unwrap().unwrap().unwrap();
    let client = client();
    let cookie = fixture_login(&client, &url).await;
    let workspace: Value = client
        .post(format!("{url}/api/workspaces"))
        .header("cookie", &cookie)
        .json(&json!({"path":root}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let base = format!("{url}/api/workspaces/{}", workspace["id"].as_str().unwrap());
    for route in ["plugin-controls", "subagent-depth", "websearch-settings", "image-settings"] {
        let denied = client
            .get(format!("{base}/{route}"))
            .query(&[("directory", &root)])
            .header("cookie", &cookie)
            .send()
            .await
            .unwrap();
        assert_eq!(denied.status(), 503, "{route}: {}", denied.text().await.unwrap());
    }
    let save = || {
        client
            .put(format!("{base}/websearch-settings"))
            .header("cookie", &cookie)
            .json(&json!({"location":{"directory":root},"scope":"global","provider":false}))
    };
    let denied = save().send().await.unwrap();
    assert_eq!(denied.status(), 503);
    assert!(denied.text().await.unwrap().contains("private fixture root"));
    assert_eq!(fs::read_to_string(foreign.join("opencode.json")).unwrap(), "{}\n");
    switched.store(true, Ordering::Relaxed);
    assert_eq!(save().send().await.unwrap().status(), 204);
    let value: Value = serde_json::from_slice(&fs::read(private.join("opencode.json")).unwrap()).unwrap();
    assert_eq!(value["websearch"], false);
    server.stdin.take().unwrap().write_all(b"shutdown\n").await.unwrap();
    assert!(timeout(Duration::from_secs(30), server.wait()).await.unwrap().unwrap().success());
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test]
async fn fixture_replaces_a_legacy_unix_npm_installation() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use sha2::{Digest, Sha512};
    use std::os::unix::fs::{PermissionsExt, symlink};

    let scratch = Scratch(scratch("fixture-legacy-upgrade"));
    let root = &scratch.0;
    let prefix = root.join("npm-prefix");
    let previous = prefix.join("lib/node_modules/opencode-ai");
    fs::create_dir_all(previous.join("bin")).unwrap();
    fs::create_dir_all(prefix.join("bin")).unwrap();
    let shim = prefix.join("bin/opencode");
    let previous_bin = previous.join("bin/opencode");
    fs::write(&previous_bin, "#!/bin/sh\nprintf '1.15.1\\n'\n").unwrap();
    fs::set_permissions(&previous_bin, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(
        previous.join("package.json"),
        r#"{"name":"opencode-ai","version":"1.15.1","bin":{"opencode":"./bin/opencode"}}"#,
    )
    .unwrap();
    symlink("../lib/node_modules/opencode-ai/bin/opencode", &shim).unwrap();

    let registry = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let registry_url = format!("http://{}/", registry.local_addr().unwrap());
    let platform = if cfg!(target_os = "macos") { "darwin" } else { "linux" };
    let arch = if cfg!(target_arch = "aarch64") { "arm64" } else { "x64" };
    let platform_name = format!("@opencode/cli-{platform}-{arch}");
    let dependencies = std::collections::BTreeMap::from([(platform_name.clone(), "2.4.99")]);
    let manifests = [
        (
            "@opencode/cli",
            json!({"name":"@opencode/cli","version":"2.4.99",
            "bin":{"opencode":"./bin/opencode.exe"},"optionalDependencies":dependencies}),
        ),
        (platform_name.as_str(), json!({"name":platform_name,"version":"2.4.99"})),
    ];
    let mut routes = axum::Router::new();
    for (index, (name, manifest)) in manifests.into_iter().enumerate() {
        let directory = root.join(format!("pack-{index}"));
        let package = directory.join("package");
        fs::create_dir_all(package.join("bin")).unwrap();
        fs::write(package.join("package.json"), manifest.to_string()).unwrap();
        fs::write(package.join("bin/opencode"), "#!/bin/sh\nprintf '2.4.99\\n'\n").unwrap();
        fs::set_permissions(package.join("bin/opencode"), fs::Permissions::from_mode(0o700)).unwrap();
        let file = directory.join("package.tgz");
        assert!(
            std::process::Command::new("tar")
                .current_dir(&directory)
                .args(["-czf", "package.tgz", "package"])
                .status()
                .unwrap()
                .success()
        );
        let bytes = fs::read(file).unwrap();
        let integrity = format!("sha512-{}", STANDARD.encode(Sha512::digest(&bytes)));
        let package_route = format!("/{}", name.replace('/', "%2f"));
        let archive = format!("{index}.tgz");
        let packument = json!({"dist-tags":{"latest":"2.4.99"}, "versions":{"2.4.99":{
            "name":name,"version":"2.4.99","dist":{"tarball":format!("{registry_url}{archive}"),"integrity":integrity}
        }}});
        routes = routes
            .route(&package_route, axum::routing::get(move || async move { axum::Json(packument) }))
            .route(&format!("/{archive}"), axum::routing::get(move || async move { bytes }));
    }
    tokio::spawn(async move { axum::serve(registry, routes).await.unwrap() });

    let (native, proof) = owned_mock(root, axum::Router::new()).await;
    let identity = root.join("identity.json");
    let mut server = Server::start_with(
        root.clone(),
        Path::new(env!("CARGO_BIN_EXE_codenomad-rs")),
        &[root.to_str().unwrap(), identity.to_str().unwrap(), "0", "fixture"],
        |cmd| {
            cmd.env("CNRS_FIXTURE_URL", native)
                .env("CNRS_FIXTURE_PROOF", proof)
                .env("CNRS_FIXTURE_PASSWORD", "private-password")
                .env("CNRS_SERVER_PASSWORD", "fixture-only")
                .env("CNRS_FIXTURE_STDIN_STOP", "1")
                .env("npm_config_registry", &registry_url);
        },
    );
    let url = server.line().await;
    let client = client();
    let cookie = fixture_login(&client, &url).await;
    let response: Value = client
        .post(format!("{url}/api/opencode/update"))
        .header("cookie", cookie)
        .json(&json!({"replaceLegacy":{"path":shim,"version":"1.15.1"}}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(response["success"], true, "{response}");
    assert!(!previous.exists());
    assert_eq!(fs::read_to_string(shim).unwrap(), "#!/bin/sh\nprintf '2.4.99\\n'\n");
    server.child.stdin.take().unwrap().write_all(b"shutdown\n").await.unwrap();
    assert!(timeout(Duration::from_secs(30), server.child.wait()).await.unwrap().unwrap().success());
}

#[tokio::test]
async fn injected_opencode_refuses_an_unmarked_root_before_writing() {
    let scratch = Scratch(scratch("unmarked-root"));
    let root = &scratch.0;
    let mut command = fixture_command(root);
    fs::remove_file(root.join(".codenomad-fixture-root")).unwrap();
    command.env("CNRS_FIXTURE_URL", "http://127.0.0.1:9/");
    let before = fs::read_dir(root).unwrap().count();
    let result = timeout(Duration::from_secs(10), command.output()).await.unwrap().unwrap();
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(!result.status.success() && result.stdout.is_empty(), "{stderr}");
    assert!(stderr.contains("Fixture launch requires a previously allocated private root"), "{stderr}");
    assert_eq!(fs::read_dir(root).unwrap().count(), before);
}

#[tokio::test]
async fn injected_opencode_requires_private_git_before_startup() {
    let scratch = Scratch(scratch("missing-fixture-git"));
    let root = &scratch.0;
    for (variable, message) in [
        ("GIT_CONFIG_NOSYSTEM", "Fixture requires GIT_CONFIG_NOSYSTEM=1"),
        ("GIT_CONFIG_GLOBAL", "Fixture requires its private GIT_CONFIG_GLOBAL"),
        ("GIT_ALLOW_PROTOCOL", "Fixture requires GIT_ALLOW_PROTOCOL=file:http:https:git"),
        ("GIT_CEILING_DIRECTORIES", "Fixture requires GIT_CEILING_DIRECTORIES"),
    ] {
        let result = timeout(
            Duration::from_secs(10),
            fixture_command(root).env("CNRS_FIXTURE_URL", "http://127.0.0.1:9/").env_remove(variable).output(),
        )
        .await
        .unwrap()
        .unwrap();
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(!result.status.success() && result.stdout.is_empty(), "{variable}: {stderr}");
        assert!(stderr.contains(message), "{variable}: {stderr}");
        assert!(!root.join("identity.data").exists());
    }
}

#[tokio::test]
async fn injected_opencode_refuses_parent_credentials_before_startup() {
    let scratch = Scratch(scratch("fixture-credentials"));
    let root = &scratch.0;
    for variable in ["CURSOR_ACCESS_TOKEN", "GH_TOKEN", "OPENAI_API_KEY", "OPENCODE_GO_AUTH_COOKIE"] {
        let output = timeout(
            Duration::from_secs(10),
            fixture_command(root)
                .env("CNRS_FIXTURE_URL", "http://127.0.0.1:9/")
                .env(variable, "fixture-only-secret")
                .output(),
        )
        .await
        .unwrap()
        .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success() && output.stdout.is_empty(), "{variable}: {stderr}");
        assert!(stderr.contains(&format!("Fixture must not inherit {variable}")), "{stderr}");
        assert!(!stderr.contains("fixture-only-secret"));
        assert!(!root.join("identity.data").exists());
    }
}

#[tokio::test]
async fn injected_opencode_refuses_a_workspace_root_outside_the_private_root() {
    let scratch = Scratch(scratch("escaped-workspace-root"));
    let private = scratch.0.join("fixture");
    let foreign = scratch.0.join("foreign");
    fs::create_dir_all(&foreign).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_codenomad-rs"));
    #[cfg(windows)]
    command.creation_flags(0x0800_0000);
    command.env_clear();
    private_fixture_environment(&mut command, &private);
    command
        .args([
            foreign.as_os_str(),
            private.join("identity.json").as_os_str(),
            "0".as_ref(),
            "fixture".as_ref(),
            private.as_os_str(),
        ])
        .env("CNRS_FIXTURE_URL", "http://127.0.0.1:9/")
        .env("CLI_UNRESTRICTED_ROOT", "1")
        .kill_on_drop(true);
    let result = timeout(Duration::from_secs(10), command.output()).await.unwrap().unwrap();
    assert!(!result.status.success() && result.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("Fixture workspace root must resolve inside its private root")
    );
}

#[tokio::test]
async fn injected_opencode_refuses_an_unproven_listener_without_sending_credentials() {
    let scratch = Scratch(scratch("unproven-daemon"));
    let root = &scratch.0;
    fs::create_dir_all(root).unwrap();
    let (_, proof) = owned_mock(root, axum::Router::new()).await;
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let record = seen.clone();
    let stub = axum::Router::new().fallback(move |uri: axum::http::Uri, headers: axum::http::HeaderMap| {
        let record = record.clone();
        async move {
            record.lock().unwrap().push((uri.path().to_owned(), headers.contains_key("authorization")));
            "not a fixture proof"
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, stub).await.unwrap() });
    let result = timeout(
        Duration::from_secs(12),
        fixture_command(root).env("CNRS_FIXTURE_URL", url).env("CNRS_FIXTURE_PROOF", proof).output(),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(!result.status.success() && result.stdout.is_empty());
    assert!(String::from_utf8_lossy(&result.stderr).contains("Fixture daemon did not prove ownership"));
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    assert!(seen[0].0.starts_with("/__codenomad_fixture/") && !seen[0].1);
}

#[tokio::test]
async fn injected_opencode_refuses_a_derived_config_path_outside_the_root() {
    let scratch = Scratch(scratch("escaped-config"));
    let root = scratch.0.join("fixture");
    let config = root.join("config");
    let foreign = scratch.0.join("foreign");
    fs::create_dir_all(&config).unwrap();
    fs::create_dir_all(&foreign).unwrap();
    let witness = foreign.join("config.yaml");
    fs::write(&witness, "server: {}\n").unwrap();
    let derived = config.join("config.yaml");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&witness, &derived).unwrap();
    #[cfg(windows)]
    if std::os::windows::fs::symlink_file(&witness, &derived).is_err() {
        // A junction is available without the optional Windows symlink privilege.
        assert!(
            Command::new("cmd.exe")
                .creation_flags(0x0800_0000)
                .args(["/d", "/c", "mklink", "/J"])
                .arg(&derived)
                .arg(&foreign)
                .output()
                .await
                .unwrap()
                .status
                .success()
        );
    }
    let (url, proof) = owned_mock(&root, axum::Router::new()).await;
    let result = timeout(
        Duration::from_secs(12),
        fixture_command(&root)
            .env("CNRS_FIXTURE_URL", url)
            .env("CNRS_FIXTURE_PROOF", proof)
            .env("CLI_CONFIG", &config)
            .output(),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(!result.status.success() && result.stdout.is_empty());
    assert!(String::from_utf8_lossy(&result.stderr).contains("Path escapes the private fixture root"));
    assert_eq!(fs::read_to_string(witness).unwrap(), "server: {}\n");
    assert!(!foreign.join("config.yaml.server-id").exists());
}

#[tokio::test]
async fn injected_opencode_refuses_storage_from_a_copied_managed_plugin_shim() {
    let scratch = Scratch(scratch("escaped-plugin"));
    let root = scratch.0.join("fixture");
    let config = root.join("native-config");
    let foreign = scratch.0.join("foreign/session-pruning");
    let assets = root.join("assets");
    fs::create_dir_all(config.join("plugins")).unwrap();
    fs::create_dir_all(&foreign).unwrap();
    fs::create_dir_all(assets.join("session-pruning")).unwrap();
    fs::write(assets.join("session-pruning/plugin.mjs"), "test bundle").unwrap();
    let old = reqwest::Url::from_file_path(foreign.join(format!("{}.mjs", "a".repeat(64)))).unwrap();
    let shim = format!(
        "// Managed by CodeNomad: session pruning lifecycle v1\nimport {{ desktopPlugin }} from {}\nexport default desktopPlugin({})\n",
        json!(old.as_str()),
        json!(foreign.join("presence"))
    );
    let entry = config.join("plugins/codenomad-session-pruning.ts");
    fs::write(&entry, &shim).unwrap();
    let discovery = config.clone();
    let stub = axum::Router::new().route(
        "/api/config",
        axum::routing::get(move || async move { axum::Json(json!([{"type":"directory","path":discovery}])) }),
    );
    let (url, proof) = owned_mock(&root, stub).await;
    let identity = root.join("identity.json");
    let args = [root.to_str().unwrap(), identity.to_str().unwrap(), "0", "fixture"];
    let mut server = Server::start_with(root.clone(), Path::new(env!("CARGO_BIN_EXE_codenomad-rs")), &args, |cmd| {
        cmd.env("CNRS_FIXTURE_URL", url)
            .env("CNRS_FIXTURE_PROOF", proof)
            .env("CNRS_FIXTURE_PASSWORD", "private-password")
            .env("CNRS_SERVER_PASSWORD", "fixture-only")
            .env("CNRS_FIXTURE_STDIN_STOP", "1")
            .env("CNRS_PLUGIN_PROFILE_ROOT", &root)
            .env("CNRS_PLUGIN_ASSETS", &assets)
            .env("CNRS_PROVISION_PLUGINS", "session-pruning");
    });
    assert!(server.line().await.starts_with("http://127.0.0.1:"));
    let status_file = identity.with_extension("data").join("plugin-provision.json");
    let status: Value = timeout(Duration::from_secs(10), async {
        loop {
            if let Ok(bytes) = fs::read(&status_file)
                && let Ok(status) = serde_json::from_slice::<Value>(&bytes)
                && !status["error"].is_null()
            {
                break status;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(status["state"], "failed");
    assert!(status["error"].as_str().unwrap().contains("Path escapes the private fixture root"), "{status}");
    assert_eq!(fs::read_to_string(entry).unwrap(), shim);
    assert_eq!(fs::read_dir(foreign).unwrap().count(), 0);
    server.child.stdin.take().unwrap().write_all(b"shutdown\n").await.unwrap();
    assert!(timeout(Duration::from_secs(30), server.child.wait()).await.unwrap().unwrap().success());
}

#[tokio::test]
async fn injected_opencode_cannot_use_host_setup() {
    let scratch = Scratch(scratch("private-opencode"));
    let root = &scratch.0;
    let fixture = root.join("fixture");
    fs::create_dir_all(&fixture).unwrap();
    let foreign = root.join("home");
    fs::create_dir_all(&foreign).unwrap();
    let name = if cfg!(windows) { "opencode2.cmd" } else { "opencode2-shim" };
    let shim = foreign.join(name);
    let marker = foreign.join("ran");
    let contents = if cfg!(windows) {
        format!("@echo off\r\necho ran>\"{}\"\r\necho 2.4.5\r\n", marker.display())
    } else {
        format!("#!/bin/sh\nprintf ran > '{}'\nprintf '2.4.5\\n'\n", marker.display())
    };
    fs::write(&shim, contents).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&shim, fs::Permissions::from_mode(0o700)).unwrap();
    }

    let registry = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let registry_url = format!("http://{}/", registry.local_addr().unwrap());
    let routes = axum::Router::new().fallback(|| async { axum::Json(json!({"dist-tags": {"latest": "2.4.99"}})) });
    tokio::spawn(async move { axum::serve(registry, routes).await.unwrap() });
    let npmrc = fixture.join("user.npmrc");
    fs::write(&npmrc, "@opencode:registry=http://127.0.0.1:9/\n").unwrap();

    let identity = fixture.join("identity.json");
    let args = [fixture.to_str().unwrap(), identity.to_str().unwrap(), "0", "fixture"];
    let (native_url, proof) = owned_mock(&fixture, axum::Router::new()).await;
    let mut server = Server::start_with(root.clone(), Path::new(env!("CARGO_BIN_EXE_codenomad-rs")), &args, |cmd| {
        cmd.env_clear()
            .env("CNRS_FIXTURE_URL", native_url)
            .env("CNRS_FIXTURE_PROOF", proof)
            .env("CNRS_FIXTURE_PASSWORD", "placeholder")
            .env("CNRS_SERVER_PASSWORD", "fixture-only")
            .env("CNRS_FIXTURE_STDIN_STOP", "1")
            .env("CLI_UNRESTRICTED_ROOT", "1")
            .env("CLI_REMOTE_CONTROL", "typo")
            .env("npm_config_registry", &registry_url)
            .env("npm_config_prefix", fixture.join("other-npm"))
            .env("npm_config_userconfig", &npmrc);
        #[cfg(windows)]
        {
            let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
            cmd.env("SystemRoot", &system).env("ComSpec", system.join(r"System32\cmd.exe"));
        }
    });
    let url = server.line().await;
    assert!(url.starts_with("http://127.0.0.1:"));
    let client = client();
    let login = client
        .post(format!("{url}/api/auth/login"))
        .json(&json!({"username": "codenomad", "password": "fixture-only"}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let cookie = login.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap();
    let get = |path| client.get(format!("{url}{path}")).header("cookie", cookie);
    let post = |path| client.post(format!("{url}{path}")).header("cookie", cookie);
    assert_eq!(post("/api/remote-control/local-pair").send().await.unwrap().status(), 501);
    let outside = post("/api/workspaces").json(&json!({"path":foreign})).send().await.unwrap();
    assert_eq!(outside.status(), 400);
    assert!(outside.text().await.unwrap().contains("Workspace directory is not authorized"));

    for repository in ["ssh://git@127.0.0.1:9/repo", "git@127.0.0.1:repo"] {
        let response = post("/api/workspaces/clone")
            .json(&json!({"repositoryUrl":repository,"destinationPath":fixture.join("clone")}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 400);
        assert!(response.text().await.unwrap().contains("SSH clones are unavailable in fixtures"));
    }
    let hosts: Value =
        get("/api/remote-servers/ssh-hosts").header("origin", &url).send().await.unwrap().json().await.unwrap();
    assert_eq!(hosts, json!({"hosts":[]}));
    client
        .patch(format!("{url}/api/storage/state/ui"))
        .header("cookie", cookie)
        .header("origin", &url)
        .json(
            &json!({"remoteServers":[{"id":"test","baseUrl":"http://127.0.0.1:9","ssh":{"host":"ssh://127.0.0.1:9"}}]}),
        )
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let preview = post("/api/remote-servers/test/connect")
        .header("origin", &url)
        .json(&json!({"username":"fixture","password":"fixture"}))
        .send()
        .await
        .unwrap();
    assert_eq!(preview.status(), 502);
    assert_eq!(preview.json::<Value>().await.unwrap(), json!({"error":"ssh_unavailable"}));

    // The test home confines POSIX login files even if the guard regresses. The
    // Windows task is account-wide, so avoid requesting its removal in this test.
    #[cfg(not(windows))]
    {
        let state: Value = get("/api/opencode/login-start").send().await.unwrap().json().await.unwrap();
        assert_eq!(state, json!({"state": "unavailable"}));
        let disable = post("/api/opencode/login-start").json(&json!({"enabled": false})).send().await.unwrap();
        assert_eq!(disable.status(), 503);
    }
    for candidate in [name, shim.to_str().unwrap()] {
        let probe: Value = post("/api/storage/binaries/validate")
            .json(&json!({"path": candidate}))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(probe["valid"], false, "{candidate}: {probe}");
        assert_eq!(probe["error"], "OpenCode fixture requires an executable in its private root");
    }
    assert!(!marker.exists());
    let update: Value = get("/api/opencode/update").send().await.unwrap().json().await.unwrap();
    assert_eq!(update["latestVersion"], "2.4.99", "{update}");
    let prefix = dunce::canonicalize(fixture).unwrap().join("npm-prefix");
    let binary = Path::new(update["binaryPath"].as_str().unwrap());
    assert!(binary.starts_with(&prefix), "{update}");

    let linked = if cfg!(windows) { prefix.join("node_modules") } else { prefix.join("lib/node_modules") };
    fs::create_dir_all(linked.parent().unwrap()).unwrap();
    let foreign_package = foreign.join("@opencode/cli");
    fs::create_dir_all(&foreign_package).unwrap();
    let witness = foreign_package.join("unchanged");
    fs::write(&witness, "foreign package").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&foreign, &linked).unwrap();
    #[cfg(windows)]
    assert!(
        Command::new("cmd.exe")
            .creation_flags(0x0800_0000)
            .args(["/d", "/c", "mklink", "/J"])
            .arg(&linked)
            .arg(&foreign)
            .output()
            .await
            .unwrap()
            .status
            .success()
    );
    let rejected = post("/api/opencode/update").json(&json!({})).send().await.unwrap();
    assert!(!rejected.status().is_success());
    let result: Value = rejected.json().await.unwrap();
    assert_eq!(result["error"], "binary_unavailable", "{result}");
    assert_eq!(fs::read_to_string(witness).unwrap(), "foreign package");
    assert!(!prefix.join(".codenomad-opencode-install.lock").exists());
    #[cfg(windows)]
    fs::remove_dir(&linked).unwrap();
    #[cfg(unix)]
    fs::remove_file(&linked).unwrap();

    server.child.stdin.take().unwrap().write_all(b"shutdown\n").await.unwrap();
    assert!(timeout(Duration::from_secs(30), server.child.wait()).await.unwrap().unwrap().success());
}

#[tokio::test]
async fn injected_opencode_refuses_host_locations_before_startup() {
    let scratch = Scratch(scratch("fixture-env-refusal"));
    let fixture = scratch.0.join("fixture");
    let foreign = scratch.0.join("foreign");
    fs::create_dir_all(&foreign).unwrap();
    let identity = fixture.join("identity.json");
    for (variable, message) in [
        ("HOME", "Fixture HOME must resolve inside its private root"),
        ("LOCALAPPDATA", "Fixture LOCALAPPDATA must resolve inside its private root"),
        ("PATH", "Fixture PATH directory is not allowlisted"),
        ("SHELL", "Fixture requires the system shell"),
    ] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_codenomad-rs"));
        #[cfg(windows)]
        command.creation_flags(0x0800_0000);
        command.env_clear();
        private_fixture_environment(&mut command, &fixture);
        command
            .args([fixture.as_os_str(), identity.as_os_str(), "0".as_ref(), "fixture".as_ref()])
            .env("CNRS_FIXTURE_URL", "http://127.0.0.1:9/")
            .env("CNRS_FIXTURE_PASSWORD", "placeholder")
            .env("CNRS_SERVER_PASSWORD", "fixture-only")
            .env(variable, &foreign)
            .kill_on_drop(true);
        let result = timeout(Duration::from_secs(10), command.output()).await.unwrap().unwrap();
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(!result.status.success() && result.stdout.is_empty(), "{variable}: {stderr}");
        assert!(stderr.contains(message), "{variable}: {stderr}");
        assert!(!identity.with_extension("data").exists());
    }
}

#[tokio::test]
async fn inherited_fixture_url_does_not_change_opencode_subcommand() {
    let scratch = Scratch(scratch("opencode-subcommand"));
    let prefix = scratch.0.join("npm");
    fs::create_dir_all(&prefix).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_codenomad-rs"));
    #[cfg(windows)]
    command.creation_flags(0x0800_0000);
    let run = command
        .args(["opencode", "status"])
        .env("CNRS_FIXTURE_URL", "http://127.0.0.1:9/")
        .env("npm_config_prefix", &prefix)
        .env("PATH", &scratch.0)
        .kill_on_drop(true);
    let output = timeout(Duration::from_secs(30), run.output()).await.unwrap().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let status: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(status["plan"], prefix.to_str().unwrap(), "{status}");
}
