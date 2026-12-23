use super::*;
use crate::host::listen_config::open_settings;
use std::path::Path;

fn prepared(command: Command) -> Launch {
    let mut launch = match command {
        Command::Serve(launch) => return *launch,
        Command::ServeFromConfig(launch) => *launch,
        _ => panic!("expected serve"),
    };
    launch.settings = open_settings(launch.settings, &mut launch.https, &mut launch.http, true).unwrap().location;
    launch
}

fn boot_launch(root: &Path, native: bool, extra: &[&str]) -> Launch {
    let args = ["serve", "--config", root.to_str().unwrap(), "--https=true", "--http=true"]
        .into_iter()
        .chain(extra.iter().copied())
        .map(str::to_owned)
        .collect::<Vec<_>>();
    prepared(parse_with_env(&args, native, None, None, None).unwrap())
}

#[test]
fn regression_boot_b4_first_native_launch_honors_migrated_listening_mode() {
    let root = crate::shared::test_dir("boot-migrate");
    let mut hosts = Vec::new();
    for (file, content) in [
        ("config.json", r#"{"preferences":{"listeningMode":"all"}}"#),
        ("config.yaml", "preferences:\n  listeningMode: all\n"),
    ] {
        let config = root.join(file.replace('.', "-"));
        std::fs::create_dir(&config).unwrap();
        std::fs::write(config.join(file), content).unwrap();
        let launch = || boot_launch(&config, true, &["--host-from-config"]);
        let first = launch();
        let second = launch();
        let restarted = second.https.unwrap().bind.ip;
        assert!(restarted.is_unspecified());
        hosts.push((file, first.https.unwrap().bind.ip, restarted));
    }
    std::fs::remove_dir_all(root).unwrap();
    assert!(hosts.iter().all(|(_, first, second)| first == second), "(file, first, restart): {hosts:?}");
}

#[test]
fn regression_boot_b5_preferred_http_yields_to_explicit_https() {
    let root = crate::shared::test_dir("boot-ports");
    let ordinary = boot_launch(&root, false, &["--host=127.0.0.1"]);
    let chosen = boot_launch(&root, false, &["--host=127.0.0.1", "--https-port=9899"]);
    std::fs::remove_dir_all(root).unwrap();
    assert_eq!((ordinary.http.port, ordinary.http.fallback), (9899, true));
    let https = chosen.https.unwrap().bind;
    assert_eq!((https.port, https.fallback), (9899, false));
    assert_ne!(
        (chosen.http.ip, chosen.http.port),
        (https.ip, https.port),
        "HTTP must yield the explicitly requested HTTPS address"
    );
}

#[test]
fn regression_boot_b7_option_terminator_preserves_preferred_ports() {
    let root = crate::shared::test_dir("boot-terminator");
    let ports = |extra: &[&str]| {
        let launch = boot_launch(&root, false, extra);
        let https = launch.https.unwrap().bind;
        (launch.http.port, launch.http.fallback, https.port, https.fallback)
    };
    let defaults = ports(&[]);
    let ignored = ports(&["--", "--http-port=1234", "--https-port=5678"]);
    std::fs::remove_dir_all(root).unwrap();
    assert_eq!(ignored, defaults, "(HTTP port, fallback, HTTPS port, fallback)");
}

#[test]
fn choosing_an_http_port_enables_http_unless_it_is_turned_off() {
    let http = |args: &[&str]| launch(args).map(|l| (l.http.ip.to_string(), l.http.port, l.http.fallback));
    let loopback = |port, fallback| Ok(("127.0.0.1".to_owned(), port, fallback));
    assert_eq!(http(&["--host", "0.0.0.0", "--https", "true", "--http-port=9899"]), loopback(9899, false));
    assert_eq!(http(&["--http-port=4100", "--http=false"]), loopback(0, true));
    assert_eq!(http(&[]), loopback(0, true));
}

#[test]
fn regression_boot_b7_option_terminator_preserves_bundled_ui() {
    let root = crate::shared::test_dir("boot-ui");
    let source = |extra: &[&str]| match boot_launch(&root, false, extra).ui {
        ui::Source::Dir(dir, kind) => (dir, kind),
        _ => panic!("expected a UI directory"),
    };
    let defaults = source(&[]);
    let ignored = source(&["--", "--ui-dir=other"]);
    std::fs::remove_dir_all(root).unwrap();
    assert_eq!(ignored, defaults);
}

#[test]
fn pair_requires_inline_syntax_for_values_starting_with_a_double_dash() {
    let parse_pair = |args: &[&str]| parse(&args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>());
    for (args, option) in [
        (&["pair", "--address", "--config=test"][..], "address"),
        (&["pair", "--invite", "--name", "--days=1"][..], "name"),
        (&["pair", "--invite", "--name", "Ada", "--days", "--config=test"], "days"),
        (&["pair", "--config", "--invites"], "config"),
        (&["pair", "--revoke-invite", "--with-devices"], "revoke-invite"),
    ] {
        assert_eq!(parse_pair(args).err().unwrap(), format!("option '--{option} <value>' argument missing"));
    }
    assert!(matches!(
        parse_pair(&["pair", "--address", "192.0.2.10"]),
        Ok(Command::Pair(_, Operation::Pair { address: Some(addr) })) if addr == "192.0.2.10"
    ));
    assert!(matches!(
        parse_pair(&["pair", "--invite", "--name=--x", "--days=1"]),
        Ok(Command::Pair(_, Operation::Invite { name, days: 1 })) if name == "--x"
    ));
}

fn launch(args: &[&str]) -> Result<Launch, String> {
    match parse(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>())? {
        cmd @ (Command::Serve(_) | Command::ServeFromConfig(_)) => Ok(prepared(cmd)),
        Command::Pair(..) => Err("pair".into()),
        Command::Upgrade(_) => Err("upgrade".into()),
        Command::Print(_) => Err("printed".into()),
    }
}

/// Tauri's exact arguments (`cli_manager.rs` `build_args`). Variables the grammar reads are left
/// to the environment of the test process, which sets none of them.
#[test]
fn desktop_arguments_and_reference_defaults() {
    let cookie = "codenomad_session_42_1700000000000";
    let prod =
        ["serve", "--host", "127.0.0.1", "--auth-cookie-name", cookie, "--generate-token", "--unrestricted-root"];
    let l = launch(&[&prod[..], &["--https", "true", "--http", "true"]].concat()).unwrap();
    assert!(l.serve && l.auth.token && !l.auth.skip && l.auth.cookie == cookie && l.auth.username == "codenomad");
    assert_eq!((l.http.ip.to_string(), l.http.port, l.http.fallback), ("127.0.0.1".into(), 9899, true));
    let https = l.https.unwrap();
    assert_eq!((https.bind.port, https.bind.fallback, https.name.as_str()), (9898, true, "localhost"));
    assert!(l.data.ends_with(std::path::Path::new(".config").join("codenomad")) && https.dir == l.data.join("tls"));
    assert_eq!(l.identity, Some(l.data.join("config.yaml.server-id")));
    assert_eq!(l.auth.file.unwrap(), l.data.join("auth.json"));
    assert_eq!((l.auth.idle.as_secs(), l.auth.absolute.as_secs()), (86400, 604800));

    let dev = [&prod[..], &["--https", "false", "--http", "true", "--http-port", "0"]].concat();
    let l = launch(&[&dev[..], &["--ui-dev-server", "http://localhost:3000", "--log-level", "info"]].concat()).unwrap();
    assert!(l.https.is_none() && (l.http.port, l.http.fallback) == (0, false));
    assert!(matches!(l.ui, ui::Source::Dev(ref u) if u.as_str() == "http://localhost:3000/"));
    let l = launch(&["--http=yes", "--https=0", "--http-port=4100", "--config", "x/custom.yml"]).unwrap();
    assert!(l.https.is_none() && (l.http.port, l.http.fallback) == (4100, false));
    assert!(l.identity.as_deref().is_some_and(|p| p.ends_with("x/custom.yml.server-id")) && l.data.ends_with("x"));
    assert!(
        launch(&["--config", "y/config.json"])
            .unwrap()
            .identity
            .as_deref()
            .is_some_and(|p| p.ends_with("y/config.yaml.server-id"))
    );
    assert!(
        launch(&["--config", "z"]).unwrap().identity.as_deref().is_some_and(|p| p.ends_with("z/config.yaml.server-id"))
    );
    assert_eq!(launch(&["--auth-cookie-name", " a b;c "]).unwrap().auth.cookie, "a_b_c");
    assert_eq!(launch(&["--host", "LOCALHOST"]).unwrap().https.unwrap().name, "localhost");
    assert_eq!(launch(&["--host", "[::ffff:10.1.2.3]"]).unwrap().https.unwrap().name, "10.1.2.3");
    assert_eq!(launch(&["--host", "::1"]).unwrap().https.unwrap().name, "[::1]");
    // Tauri's "all interfaces" listening mode (`cli_manager.rs` `resolve_listening_host`).
    let all_interfaces = launch(&[
        "serve",
        "--host",
        "0.0.0.0",
        "--auth-cookie-name",
        cookie,
        "--generate-token",
        "--unrestricted-root",
        "--https",
        "true",
        "--http",
        "true",
    ])
    .unwrap();
    assert_eq!(all_interfaces.http.ip.to_string(), "127.0.0.1");
    let https_all = all_interfaces.https.unwrap();
    assert_eq!((https_all.bind.ip.to_string(), https_all.name.as_str()), ("0.0.0.0".into(), "localhost"));
    let ipv6_all = launch(&["--host", "::", "--https", "true", "--http", "true"]).unwrap();
    assert_eq!(ipv6_all.http.ip.to_string(), "127.0.0.1");
    assert_eq!(ipv6_all.https.unwrap().bind.ip.to_string(), "::");
}

#[test]
fn native_launch_uses_selected_config_only_for_unlocked_https_without_host_override() {
    let root = crate::shared::test_dir("listen-config");
    let config = root.join("profile.yml");
    std::fs::write(root.join("config.yaml"), "server:\n  listeningMode: all\n").unwrap();
    let launch = |native, locked: Option<&str>, extra: &[&str]| {
        let args = ["serve", "--host-from-config", "--http", "true", "--config", config.to_str().unwrap()]
            .into_iter()
            .chain(extra.iter().copied())
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let launch = prepared(parse_with_policy(&args, native, locked.map(OsStr::new)).unwrap());
        assert_eq!(launch.http.ip.to_string(), "127.0.0.1");
        launch
    };
    let https_host = |launch: Launch| launch.https.unwrap().bind.ip.to_string();
    assert_eq!(https_host(launch(true, None, &[])), "127.0.0.1");
    std::fs::create_dir(&config).unwrap();
    assert_eq!(https_host(launch(true, None, &[])), "127.0.0.1");
    std::fs::remove_dir(&config).unwrap();
    for (contents, expected) in [
        ("server:\n  listeningMode: all # LAN\n", "0.0.0.0"),
        ("server:\n  listeningMode: local\n", "127.0.0.1"),
        ("server:\n  listeningMode: [all]\n", "127.0.0.1"),
        ("server:\n  listeningMode: all\nbroken: [\n", "127.0.0.1"),
        ("server:\n  listeningMode: all\n? [invalid, key]\n: value\n", "127.0.0.1"),
    ] {
        std::fs::write(&config, contents).unwrap();
        assert_eq!(https_host(launch(true, None, &[])), expected, "{contents}");
    }

    std::fs::write(&config, "server:\n  listeningMode: all\n").unwrap();
    let locked = launch(true, Some("127.0.0.1"), &["--host", "::"]);
    assert!(locked.host_locked);
    assert_eq!(https_host(locked), "127.0.0.1");
    assert_eq!(https_host(launch(true, None, &["--host", "127.0.0.1"])), "127.0.0.1");
    assert_eq!(https_host(launch(false, None, &[])), "127.0.0.1");
    assert!(launch(true, None, &["--https", "false"]).https.is_none());
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn desktop_launch_prefers_the_saved_https_port_without_losing_fallback() {
    let root = crate::shared::test_dir("https-port-config");
    let config = root.join("config.yaml");
    let ports = |contents: &str, native, extra: &[&str]| {
        std::fs::write(&config, contents).unwrap();
        let args = ["serve", "--host-from-config", "--http", "true", "--config", config.to_str().unwrap()]
            .into_iter()
            .chain(extra.iter().copied())
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let launch = prepared(parse_with_policy(&args, native, None).unwrap());
        let https = launch.https.unwrap().bind;
        (https.port, https.fallback, launch.http.port)
    };
    assert_eq!(ports("server:\n  httpsPort: 10443\n", true, &[]), (10443, true, 9899));
    // Both interfaces: HTTPS on 0.0.0.0 would share the loopback HTTP port without an error.
    let all = "server:\n  listeningMode: all\n  httpsPort: 9899\n";
    assert_eq!(ports(all, true, &[]), (9899, true, 0));
    assert_eq!(ports("server:\n  httpsPort: 9899\n", true, &[]), (9899, true, 0));
    for invalid in ["80", "70000", "\"10443\"", "null"] {
        assert_eq!(ports(&format!("server:\n  httpsPort: {invalid}\n"), true, &[]), (9898, true, 9899));
    }
    assert_eq!(ports("server:\n  httpsPort: 10443\n", true, &["--https-port", "0"]), (0, false, 9899));
    assert_eq!(ports("server:\n  httpsPort: 10443\n", false, &[]), (9898, true, 9899));
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn refusals_follow_the_reference_wording() {
    for (args, message) in [
        (&["--https", "no", "--http", "off"][..], "At least one listener must be enabled (--https or --http)"),
        (&["--http-port", "70000"], "Port must be an integer between 0 and 65535 (got '70000')"),
        (&["--http-port", "1.5"], "Port must be an integer between 0 and 65535 (got '1.5')"),
        (&["--host"], "option '--host <value>' argument missing"),
        (&["--bogus"], "unknown option '--bogus'"),
        (&["-x"], "unknown option '-x'"),
        (&["--generate-token=1"], "option '--generate-token' does not take an argument"),
        (&["--tls-key", "k.pem"], "--tls-key and --tls-cert must be provided together"),
        (&["--host", "fe80::1%eth0"], "IPv6 zone identifiers are not supported in --host"),
        (
            &["--upgrade", "1.2.3"],
            "unsupported update channel '1.2.3' for --upgrade (expected stable, preview, or alpha)",
        ),
        (&["--launch"], "--launch is not supported by the Rust server"),
        (
            &["--host", "0.0.0.0", "--https", "false", "--http", "true"],
            "--host 0.0.0.0: the Rust server serves HTTP on 127.0.0.1 only",
        ),
        (
            &["--host", "192.168.1.4", "--https", "false", "--http", "true"],
            "--host 192.168.1.4: the Rust server serves HTTP on 127.0.0.1 only",
        ),
    ] {
        assert_eq!(launch(args).err().as_deref(), Some(message), "{args:?}");
    }
    assert!(matches!(parse(&["serve".into(), "-v".into()]), Ok(Command::Print(v)) if v == crate::config::VERSION));
    assert!(matches!(parse(&["--help".into()]), Ok(Command::Print(h)) if h.contains("--dangerously-skip-auth")));
    assert!(serves(&[]) && serves(&["serve".into()]) && serves(&["--host".into()]) && !serves(&["root".into()]));
    assert_eq!(parse_port(""), Ok(0));
    assert_eq!(resolve_host("  ", "--host"), Ok("127.0.0.1".into()));
    assert_eq!(parse_locked_host(""), Ok(None));
    assert_eq!(parse_locked_host(" \t ").err().as_deref(), Some("CODENOMAD_LOCKED_HOST must be an address"));
    assert_eq!(parse_locked_host(" LOCALHOST "), Ok(Some("127.0.0.1".into())));
    assert_eq!(parse_locked_host("10.20.0.7"), Ok(Some("10.20.0.7".into())));
    assert!(parse_locked_host("fe80::1%eth0").unwrap_err().contains("CODENOMAD_LOCKED_HOST"));
}

#[test]
fn log_destination_and_level_follow_flag_env_and_default_precedence() {
    let parse_log = |args: &[&str], env_dest: Option<&str>, env_level: Option<&str>| {
        let owned: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
        let Command::Serve(launch) = parse_with_env(&owned, false, None, env_dest.map(OsStr::new), env_level).unwrap()
        else {
            panic!("expected serve launch");
        };
        (launch.data, launch.log_destination, launch.log_level)
    };

    let (base, dest, level) = parse_log(&["--config", "cfg/custom.yml"], None, None);
    assert_eq!(dest, log_file::Destination::Default(base.join("logs").join("server.log")));
    assert_eq!(level, log_file::Level::Info);

    let (_, dest, level) = parse_log(&["--config", "cfg"], Some("env/out.log"), Some("debug"));
    assert_eq!(dest, log_file::Destination::File(PathBuf::from("env/out.log")));
    assert_eq!(level, log_file::Level::Debug);

    let (_, dest, level) = parse_log(
        &["--config", "cfg", "--log-destination", "flag/out.log", "--log-level", "warn"],
        Some("env/out.log"),
        Some("debug"),
    );
    assert_eq!(dest, log_file::Destination::File(PathBuf::from("flag/out.log")));
    assert_eq!(level, log_file::Level::Warn);

    let (_, dest, _) = parse_log(&["--config", "cfg"], Some("stdout"), None);
    assert_eq!(dest, log_file::Destination::Stdout);

    let (_, dest, _) = parse_log(&["--config", "cfg", "--log-destination", "stdout"], Some("env/out.log"), None);
    assert_eq!(dest, log_file::Destination::Stdout);

    let (base, dest, _) = parse_log(&["--config", "cfg", "--log-destination", ""], Some("env/out.log"), None);
    assert_eq!(dest, log_file::Destination::Default(base.join("logs").join("server.log")));
}

#[test]
fn allow_local_shutdown_defaults_off_and_accepts_flag() {
    let parse_flag = |args: &[&str]| {
        let owned: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
        let Command::Serve(launch) = parse_with_env(&owned, false, None, None, None).unwrap() else {
            panic!("expected serve launch");
        };
        launch.allow_local_shutdown
    };
    assert!(!parse_flag(&["serve", "--config", "cfg"]));
    assert!(parse_flag(&["serve", "--config", "cfg", "--allow-local-shutdown"]));
}

#[test]
fn desktop_daemon_enables_host_from_config_shutdown_and_eager_opencode_without_native_parent() {
    let root = crate::shared::test_dir("desktop-daemon-cli");
    let config = root.join("config.yaml");
    std::fs::write(&config, "server:\n  listeningMode: all\n  httpsPort: 10443\n").unwrap();
    let args = [
        "serve",
        "--desktop-daemon",
        "--host-from-config",
        "--start-opencode-on-boot",
        "--http",
        "true",
        "--config",
        config.to_str().unwrap(),
    ]
    .into_iter()
    .map(str::to_owned)
    .collect::<Vec<_>>();
    let cmd = parse_with_policy(&args, false, None).unwrap();
    assert!(
        matches!(cmd, Command::ServeFromConfig(_)),
        "--desktop-daemon must honor --host-from-config without native_parent"
    );
    let launch = prepared(cmd);
    assert!(launch.desktop_daemon);
    assert!(launch.allow_local_shutdown);
    assert!(launch.start_opencode_on_boot);
    assert!(launch.auth.managed_local);
    let https = launch.https.unwrap().bind;
    assert_eq!(https.ip.to_string(), "0.0.0.0");
    assert_eq!(https.port, 10443);
    assert_eq!(launch.http.ip.to_string(), "127.0.0.1");
    std::fs::remove_dir_all(&root).unwrap();
}
