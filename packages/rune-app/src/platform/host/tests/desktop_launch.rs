use super::*;

#[test]
fn desktop_launch_builds_standard_and_named_profiles_and_sanitizes_env() {
    // Verify SHA-256 scope suffixes against shared Electron/Tauri data-profile vectors.
    assert_eq!(
        config::scope_suffix("dev", "/home/dev/.config/codenomad/config.yaml"),
        "6698b32b9d7b4a38"
    );
    assert_eq!(
        config::scope_suffix("dev", r"c:\users\dev\.config\codenomad\config.yaml"),
        "adceedb0dd29790c"
    );
    assert_eq!(
        config::scope_suffix("stable", "/work/other/config.yaml"),
        "218200c29d8465d1"
    );

    let root = fresh_root("desktop-config");
    let install_dir = root.join("install");
    let home = root.join("home");
    let local_data = root.join("local-data");
    fs::create_dir_all(&install_dir).unwrap();
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&local_data).unwrap();
    let sibling = install_dir.join(config::SERVER_BINARY_NAME);
    fs::write(&sibling, b"server").unwrap();

    let mut inherited = std::collections::BTreeMap::<std::ffi::OsString, std::ffi::OsString>::new();
    inherited.insert("HOME".into(), home.clone().into_os_string());
    inherited.insert("USERPROFILE".into(), home.clone().into_os_string());
    inherited.insert("LOCALAPPDATA".into(), local_data.clone().into_os_string());
    inherited.insert("XDG_DATA_HOME".into(), local_data.clone().into_os_string());
    inherited.insert("MY_DESKTOP_VAR".into(), "keep-me".into());
    inherited.insert("RUNE_BACKEND".into(), "http://127.0.0.1:9999/".into());
    inherited.insert("RUNE_NO_AUTOLAUNCH".into(), "1".into());
    inherited.insert("CNRS_FIXTURE_URL".into(), "http://127.0.0.1:1/".into());
    inherited.insert("CODENOMAD_SERVER_PASSWORD".into(), "leaked".into());
    inherited.insert("CODENOMAD_SKIP_AUTH".into(), "1".into());
    inherited.insert("CODENOMAD_LOCKED_HOST".into(), "127.0.0.1".into());
    inherited.insert("CLI_HOST".into(), "0.0.0.0".into());
    inherited.insert("CLI_LAUNCH".into(), "1".into());
    inherited.insert("ELECTRON_RUN_AS_NODE".into(), "1".into());

    // 1. Standard default desktop launch (no CODENOMAD_PROFILE).
    let cfg = LaunchConfig::desktop_with_env(sibling.clone(), &install_dir, &inherited).unwrap();
    assert_eq!(cfg.profile, "stable");
    assert_eq!(cfg.working_directory, home);
    assert_eq!(
        cfg.config_file,
        home.join(".config").join("codenomad").join("config.yaml")
    );
    assert!(!cfg.ephemeral_ports);
    let default_state = cfg.state_directory().expect("desktop state directory");
    assert_eq!(default_state.file_name().unwrap(), "default");
    assert!(
        default_state.parent().unwrap().is_dir(),
        "state parent must exist for storage::native::Files::open"
    );

    let command = cfg.command("desktop-cookie").unwrap();
    let args: Vec<String> = command
        .get_args()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        args,
        vec![
            "serve",
            "--host-from-config",
            "--auth-cookie-name",
            "desktop-cookie",
            "--generate-token",
            "--unrestricted-root",
            "--https",
            "true",
            "--http",
            "true",
        ]
    );
    let env: std::collections::BTreeMap<_, _> = command
        .get_envs()
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                v.map(|v| v.to_string_lossy().into_owned()),
            )
        })
        .collect();
    assert_eq!(env["CODENOMAD_NATIVE_PARENT"].as_deref(), Some("1"));
    assert_eq!(env["CODENOMAD_LOCKED_HOST"].as_deref(), Some("127.0.0.1"));
    assert_eq!(env["CODENOMAD_PROFILE"].as_deref(), Some("stable"));
    assert_eq!(env["CODENOMAD_UPDATE_CHANNEL"].as_deref(), Some("stable"));
    assert_eq!(
        env["CODENOMAD_PROFILE_CONFIG_IDENTITY"].as_deref(),
        Some(cfg.config_identity.as_str())
    );
    assert_eq!(
        env["CLI_CONFIG"].as_deref(),
        Some(cfg.config_file.to_string_lossy().as_ref())
    );
    assert_eq!(env["MY_DESKTOP_VAR"].as_deref(), Some("keep-me"));
    for stripped in [
        "RUNE_BACKEND",
        "RUNE_NO_AUTOLAUNCH",
        "CNRS_FIXTURE_URL",
        "CODENOMAD_SERVER_PASSWORD",
        "CODENOMAD_SKIP_AUTH",
        "CLI_HOST",
        "CLI_LAUNCH",
        "ELECTRON_RUN_AS_NODE",
    ] {
        assert!(!env.contains_key(stripped), "must strip {stripped}");
    }

    // 2. Named profile (`CODENOMAD_PROFILE= Work `) scopes Rune UI state independently.
    let mut named_env = inherited.clone();
    named_env.insert("CODENOMAD_PROFILE".into(), " Work ".into());
    let named = LaunchConfig::desktop_with_env(sibling.clone(), &install_dir, &named_env).unwrap();
    assert_eq!(named.profile, "work");
    let named_state = named.state_directory().unwrap();
    assert_ne!(named_state, default_state);
    assert!(
        named_state
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("work-")
    );

    // 3. Explicit `CODENOMAD_PROFILE=default` resolves to `stable` and default state dir.
    let mut explicit_default = inherited.clone();
    explicit_default.insert("CODENOMAD_PROFILE".into(), "default".into());
    let def =
        LaunchConfig::desktop_with_env(sibling.clone(), &install_dir, &explicit_default).unwrap();
    assert_eq!(def.profile, "stable");
    assert_eq!(def.state_directory().unwrap(), default_state);

    for (channel, key) in [("default", "default"), (" /Équipe ", "-quipe")] {
        let mut alias = inherited.clone();
        alias.insert("CODENOMAD_UPDATE_CHANNEL".into(), channel.into());
        let config = LaunchConfig::desktop_with_env(sibling.clone(), &install_dir, &alias).unwrap();
        assert_eq!(config.profile, key);
        assert_ne!(config.state_directory().unwrap(), default_state);
        let command = config.command("desktop-cookie").unwrap();
        assert!(command.get_envs().any(|(name, value)| {
            name == "CODENOMAD_UPDATE_CHANNEL" && value.is_some_and(|value| value == key)
        }));
    }

    // 4. Custom CLI_CONFIG normalizes legacy .json to config.yaml and scopes state dir.
    let mut custom_cfg = inherited.clone();
    custom_cfg.insert("CLI_CONFIG".into(), "~/custom/config.json".into());
    let custom =
        LaunchConfig::desktop_with_env(sibling.clone(), &install_dir, &custom_cfg).unwrap();
    assert_eq!(custom.config_file, home.join("custom").join("config.yaml"));
    assert_ne!(custom.state_directory().unwrap(), default_state);
    assert!(
        custom
            .state_directory()
            .unwrap()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("stable-")
    );

    // 5. Invalid CODENOMAD_PROFILE fails closed instead of falling back to default.
    let mut invalid_env = inherited;
    invalid_env.insert("CODENOMAD_PROFILE".into(), "../escape".into());
    assert!(LaunchConfig::desktop_with_env(sibling, &install_dir, &invalid_env).is_err());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn desktop_launch_isolated_install_dir_round_trip() {
    let root = fresh_root("desktop-install-roundtrip");
    let install_dir = root.join("app");
    let home = root.join("home");
    let local_data = root.join("local");
    fs::create_dir_all(&install_dir).unwrap();
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&local_data).unwrap();

    let fake_rune = install_dir.join(if cfg!(windows) {
        "codenomad-rune.exe"
    } else {
        "codenomad-rune"
    });
    fs::write(&fake_rune, b"rune").unwrap();
    let sibling = install_dir.join(config::SERVER_BINARY_NAME);

    let mut env = std::collections::BTreeMap::<std::ffi::OsString, std::ffi::OsString>::new();
    for (k, v) in std::env::vars_os() {
        let upper = k.to_string_lossy().to_ascii_uppercase();
        if matches!(
            upper.as_str(),
            "PATH" | "PATHEXT" | "SYSTEMROOT" | "WINDIR" | "COMSPEC" | "SYSTEMDRIVE"
        ) {
            env.insert(k, v);
        }
    }
    env.insert("HOME".into(), home.clone().into_os_string());
    env.insert("USERPROFILE".into(), home.clone().into_os_string());
    env.insert("APPDATA".into(), root.join("roaming").into_os_string());
    env.insert("LOCALAPPDATA".into(), local_data.clone().into_os_string());
    env.insert("XDG_DATA_HOME".into(), local_data.clone().into_os_string());
    env.insert(
        "XDG_CONFIG_HOME".into(),
        home.join(".config").into_os_string(),
    );
    env.insert("TEMP".into(), root.join("tmp").into_os_string());
    env.insert("TMP".into(), root.join("tmp").into_os_string());
    fs::create_dir_all(root.join("tmp")).unwrap();
    fs::create_dir_all(root.join("roaming")).unwrap();

    if let Some(real_server) = std::env::var_os("CODENOMAD_HOST_TEST_SERVER").map(PathBuf::from) {
        // Real sibling codenomad-rs in an isolated install folder (never touches real OS profile).
        fs::copy(&real_server, &sibling).unwrap();
        let cfg_dir = home.join(".config").join("codenomad");
        fs::create_dir_all(&cfg_dir).unwrap();
        let blocked_cli = root.join("disabled-opencode-cli");
        fs::write(
            cfg_dir.join("config.yaml"),
            serde_json::to_vec_pretty(
                &serde_json::json!({"server": {"opencodeBinary": blocked_cli}}),
            )
            .unwrap(),
        )
        .unwrap();
        env.insert("CODENOMAD_REMOTE_CONTROL".into(), "disabled".into());

        let discovered = discover_sibling_server(&fake_rune).expect("discover sibling server");
        assert_eq!(discovered, sibling);
        let mut config = LaunchConfig::desktop_with_env(discovered, &install_dir, &env).unwrap();
        config.ephemeral_ports = true;
        let state_dir = config.state_directory().unwrap();
        let mut child = Controller::default().launch(config).unwrap();
        let backend = child.connect().unwrap();
        assert_eq!(
            crate::platform::block_on(async {
                backend
                    .client
                    .get(format!("{}api/meta", backend.base))
                    .send()
                    .await
            })
            .unwrap()
            .status(),
            200
        );
        let report = child.stop().unwrap();
        assert!(!report.forced && report.native_cleanup_confirmed && report.exit_code == Some(0));
        assert!(state_dir.parent().unwrap().is_dir());
    } else {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let server_thread = thread::spawn(move || {
                use std::io::{Read, Write};
                if let Ok((mut stream, _)) = listener.accept() {
                    let mut buf = [0u8; 4096];
                    let _ = stream.read(&mut buf);
                    let body = r#"{"authenticated":true,"username":"opencode"}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nSet-Cookie: desktop=ok; HttpOnly\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                }
            });
            fs::write(
                &sibling,
                format!(
                    "#!/bin/sh\n\
                     [ \"$CODENOMAD_NATIVE_PARENT\" = \"1\" ] || exit 11\n\
                     printf 'CODENOMAD_BOOTSTRAP_TOKEN:desktop-bootstrap-tok\\n'\n\
                     printf 'Local Connection URL : http://127.0.0.1:{port}\\n'\n\
                     while IFS= read -r line; do\n\
                       if [ \"$line\" = \"codenomad:shutdown\" ]; then\n\
                         printf 'CODENOMAD_SHUTDOWN_STATUS:complete\\n'\n\
                         exit 0\n\
                       fi\n\
                     done\n\
                     exit 1\n"
                ),
            )
            .unwrap();
            fs::set_permissions(&sibling, fs::Permissions::from_mode(0o755)).unwrap();

            let discovered = discover_sibling_server(&fake_rune).expect("discover sibling server");
            assert_eq!(discovered, sibling);
            let config = LaunchConfig::desktop_with_env(discovered, &install_dir, &env).unwrap();
            let mut child = Controller::default().launch(config).unwrap();
            let backend = child.connect().unwrap();
            assert_eq!(backend.base, format!("http://127.0.0.1:{port}/"));
            let report = child.stop().unwrap();
            assert!(
                !report.forced && report.native_cleanup_confirmed && report.exit_code == Some(0)
            );
            server_thread.join().unwrap();
        }
        #[cfg(windows)]
        {
            fs::write(&sibling, b"stub-server").unwrap();
            let discovered = discover_sibling_server(&fake_rune).expect("discover sibling server");
            assert_eq!(discovered, sibling);
            let config = LaunchConfig::desktop_with_env(discovered, &install_dir, &env).unwrap();
            let state_dir = config.state_directory().expect("desktop state directory");
            assert!(state_dir.starts_with(local_data.join("CodeNomad").join("rune")));
            assert!(state_dir.parent().unwrap().is_dir());
            assert!(config.command("desktop-cookie").is_ok());
        }
    }

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn desktop_profile_lease_enforces_exclusivity_releases_on_drop_and_isolates_profiles() {
    let root = fresh_root("desktop-lease");
    let home = root.join("home");
    let local_data = root.join("local-data");
    let install_dir = root.join("install");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&local_data).unwrap();
    fs::create_dir_all(&install_dir).unwrap();
    let server = install_dir.join(if cfg!(windows) {
        "codenomad-rs.exe"
    } else {
        "codenomad-rs"
    });
    fs::write(&server, b"stub-server").unwrap();

    let mut base_env = std::collections::BTreeMap::new();
    base_env.insert("USERPROFILE".into(), home.clone().into_os_string());
    base_env.insert("HOME".into(), home.clone().into_os_string());
    base_env.insert("LOCALAPPDATA".into(), local_data.clone().into_os_string());
    base_env.insert("XDG_DATA_HOME".into(), local_data.clone().into_os_string());

    let cfg_default_a = LaunchConfig::desktop_with_env(server.clone(), &home, &base_env).unwrap();
    let cfg_default_b = LaunchConfig::desktop_with_env(server.clone(), &home, &base_env).unwrap();
    assert_eq!(cfg_default_a.desktop_lock, cfg_default_b.desktop_lock);
    let lock_path = cfg_default_a
        .desktop_lock
        .clone()
        .expect("desktop lock path");
    assert_eq!(
        lock_path.file_name().and_then(|n| n.to_str()),
        Some("default.host.lock")
    );

    // First acquisition succeeds; second concurrent acquisition and Controller::launch fail closed.
    let lease_a = super::super::lease::acquire(&cfg_default_a)
        .unwrap()
        .expect("desktop lease acquired");
    let err = super::super::lease::acquire(&cfg_default_b)
        .err()
        .expect("second lease must be busy");
    assert_eq!(err.kind(), std::io::ErrorKind::WouldBlock);
    let launch_err = Controller::default()
        .launch(cfg_default_b)
        .err()
        .expect("concurrent Controller::launch must fail before spawning");
    assert_eq!(launch_err.kind(), std::io::ErrorKind::WouldBlock);

    // Distinct named profile and distinct CLI_CONFIG hold independent leases concurrently.
    let mut dev_env = base_env.clone();
    dev_env.insert("CODENOMAD_PROFILE".into(), "dev".into());
    let cfg_dev = LaunchConfig::desktop_with_env(server.clone(), &home, &dev_env).unwrap();
    let _lease_dev = super::super::lease::acquire(&cfg_dev)
        .unwrap()
        .expect("distinct profile lease succeeds concurrently");

    let mut custom_env = base_env.clone();
    let custom_cfg = root.join("custom-cfg");
    custom_env.insert("CLI_CONFIG".into(), custom_cfg.into_os_string());
    let cfg_custom = LaunchConfig::desktop_with_env(server.clone(), &home, &custom_env).unwrap();
    let _lease_custom = super::super::lease::acquire(&cfg_custom)
        .unwrap()
        .expect("distinct CLI_CONFIG lease succeeds concurrently");

    // Dropping the owner lease immediately releases the profile for the next launch.
    drop(lease_a);
    let lease_reacquired = super::super::lease::acquire(&cfg_default_a)
        .unwrap()
        .expect("lease reacquired after drop");
    drop(lease_reacquired);

    #[cfg(unix)]
    {
        let target = root.join("outside.lock");
        fs::write(&target, b"outside").unwrap();
        let _ = fs::remove_file(&lock_path);
        std::os::unix::fs::symlink(&target, &lock_path).unwrap();
        assert!(super::super::lease::acquire(&cfg_default_a).is_err());
    }

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn standalone_state_directory_isolates_remote_backends_from_local_desktop_profile() {
    let root = fresh_root("standalone-state");
    let home = root.join("home");
    let local_data = root.join("local-data");
    let install_dir = root.join("install");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&local_data).unwrap();
    fs::create_dir_all(&install_dir).unwrap();
    let server = install_dir.join(if cfg!(windows) {
        "codenomad-rs.exe"
    } else {
        "codenomad-rs"
    });
    fs::write(&server, b"stub-server").unwrap();

    let mut env = std::collections::BTreeMap::new();
    env.insert("USERPROFILE".into(), home.clone().into_os_string());
    env.insert("HOME".into(), home.clone().into_os_string());
    env.insert("LOCALAPPDATA".into(), local_data.clone().into_os_string());
    env.insert("XDG_DATA_HOME".into(), local_data.clone().into_os_string());

    let local_cfg = LaunchConfig::desktop_with_env(server, &home, &env).unwrap();
    let local_dir = local_cfg.state_directory().expect("local desktop dir");
    let remote = |base| config::standalone_state_directory_with_env(base, &home, &env);
    let remote_a = remote("http://192.168.1.20:3000/").unwrap();
    let remote_a_norm = remote("HTTP://192.168.1.20:3000").unwrap();
    let remote_b = remote("http://192.168.1.21:3000/").unwrap();

    assert_eq!(remote_a, remote_a_norm);
    assert_ne!(remote_a, local_dir);
    assert_ne!(remote_a, remote_b);
    assert!(
        remote_a
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("remote-"))
    );
    assert!(remote_a.parent().unwrap().is_dir());
    assert!(remote("   ").is_none());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn discover_sibling_server_works_in_macos_app_bundle_with_resources_layout() {
    let root = fresh_root("macos-bundle-layout");
    let app = root.join("CodeNomad Rune.app");
    let macos = app.join("Contents").join("MacOS");
    let resources = app.join("Contents").join("Resources");
    fs::create_dir_all(&macos).unwrap();
    fs::create_dir_all(resources.join("plugins").join("memory")).unwrap();
    fs::create_dir_all(resources.join("public")).unwrap();
    fs::write(
        resources.join("plugins").join("memory").join("plugin.mjs"),
        b"",
    )
    .unwrap();
    fs::write(
        resources.join("public").join("index.html"),
        b"<!doctype html>",
    )
    .unwrap();

    let rune_exe = macos.join("codenomad-rune");
    let server_exe = macos.join(config::SERVER_BINARY_NAME);
    fs::write(&rune_exe, b"rune").unwrap();
    assert_eq!(discover_sibling_server(&rune_exe), None);

    fs::write(&server_exe, b"server").unwrap();
    assert_eq!(discover_sibling_server(&rune_exe), Some(server_exe));

    let _ = fs::remove_dir_all(&root);
}
