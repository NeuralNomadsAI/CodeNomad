use super::*;

#[cfg(not(mobile))]
fn remote_connection_env(
    home: &std::path::Path,
) -> std::collections::BTreeMap<std::ffi::OsString, std::ffi::OsString> {
    fs::write(home.join(config::SERVER_BINARY_NAME), b"unused").unwrap();
    let mut env = std::collections::BTreeMap::new();
    for key in ["USERPROFILE", "HOME", "LOCALAPPDATA", "XDG_DATA_HOME"] {
        env.insert(key.into(), home.as_os_str().to_owned());
    }
    env.insert("CODENOMAD_PROFILE".into(), "team".into());
    env
}

#[cfg(not(mobile))]
#[test]
fn diagnosis_boot_manual_connection_preserves_drafts_across_configs() {
    use crate::platform::storage::{
        Store,
        windows::{Start, Window},
    };

    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let exe = home.join(config::SERVER_BINARY_NAME);
    let env = remote_connection_env(home);
    let cwd = home.join("work");
    fs::create_dir(&cwd).unwrap();
    let base = "https://example.test/";
    let legacy = config::standalone_state_directory_with_env(base, &cwd, &env).unwrap();
    assert_eq!(legacy.file_name().unwrap(), "remote-3579be22ae3d592b");
    let draft = br#"[["srv","project","/project","a.txt",null,"draft A",null]]"#;
    assert!(crate::files::document::store::Store::default().hydrate_file_drafts(draft));
    let open = |config: &str, save: bool| {
        let mut env = env.clone();
        env.insert("CLI_CONFIG".into(), config.into());
        let profile = LaunchConfig::desktop_with_env(exe.clone(), &cwd, &env)
            .unwrap()
            .state_directory()
            .unwrap();
        let window = Window::open(profile, Start::Ordinary).unwrap().unwrap();
        assert!(window.is_main());
        let remote = config::standalone_state_directory_with_env(base, &cwd, &env).unwrap();
        crate::platform::block_on(async {
            let store = Store::open_window(
                remote,
                window.profile.clone(),
                window.leads_profile,
                window.is_main(),
            )
            .await
            .unwrap();
            if save {
                assert!(store.start_file_drafts_save(draft.to_vec()).await.unwrap());
            }
            store.load_file_drafts().await.unwrap()
        })
    };
    let original = Some(draft.to_vec());
    assert_eq!(open("", true), original);
    assert_eq!(open("a", false), None);
    assert_eq!(open("a", true), original);
    assert_eq!(open("~/work/a/config.json", false), original);
    assert_eq!(open("b", false), None);
    assert_eq!(open("a", false), original);
    assert_eq!(open("~/.config/codenomad/config.json", false), original);
}

#[cfg(not(mobile))]
#[test]
fn diagnosis_boot_manual_connection_reopens_legacy_drafts_only_for_their_owner() {
    use crate::platform::storage::{
        Store,
        windows::{Start, Window},
    };

    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let exe = home.join(config::SERVER_BINARY_NAME);
    let env = remote_connection_env(home);
    let base = "https://example.test/";
    let legacy = config::standalone_state_directory_with_env(base, home, &env).unwrap();
    let window = |env| {
        let profile = LaunchConfig::desktop_with_env(exe.clone(), home, env)
            .unwrap()
            .state_directory()
            .unwrap();
        Window::open(profile, Start::Ordinary).unwrap().unwrap()
    };
    let mut custom = env.clone();
    custom.insert("CLI_CONFIG".into(), "custom".into());
    let mut other = env.clone();
    other.insert("CLI_CONFIG".into(), "other".into());
    let draft = br#"[["srv","project","/project","a.txt",null,"saved before upgrade",null]]"#;
    let owner = window(&custom);
    crate::platform::block_on(async {
        let old = Store::open_window(legacy.clone(), owner.profile.clone(), true, true)
            .await
            .unwrap();
        assert!(old.start_file_drafts_save(draft.to_vec()).await.unwrap());
    });
    drop(owner);
    for (current, expected) in [
        (&env, None),
        (&other, None),
        (&custom, Some(draft.as_slice())),
    ] {
        let active = window(current);
        assert!(active.is_main());
        let remote = config::standalone_state_directory_with_env(base, home, current).unwrap();
        let saved = crate::platform::block_on(async {
            let store = Store::open_window(remote, active.profile.clone(), true, true)
                .await
                .unwrap();
            store.load_file_drafts().await.unwrap()
        });
        assert_eq!(saved.as_deref(), expected);
    }
    let mut explicit = env;
    explicit.insert("RUNE_BACKEND".into(), base.into());
    let remote = config::standalone_state_directory_with_env(base, home, &explicit).unwrap();
    assert_ne!(remote, legacy);
    assert_eq!(
        fs::read(legacy.join("workspace-file-drafts.json")).unwrap(),
        draft
    );
}

#[cfg(not(mobile))]
#[test]
fn diagnosis_boot_manual_connection_preserves_unattributed_legacy_drafts() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let mut env = remote_connection_env(home);
    let base = "https://example.test/";
    let legacy = config::standalone_state_directory_with_env(base, home, &env).unwrap();
    fs::create_dir(&legacy).unwrap();
    let file = legacy.join("workspace-file-drafts.json");
    fs::write(&file, b"unattributed").unwrap();
    for config in ["", "custom"] {
        env.insert("CLI_CONFIG".into(), config.into());
        let remote = config::standalone_state_directory_with_env(base, home, &env).unwrap();
        assert_ne!(remote, legacy);
    }
    assert_eq!(fs::read(file).unwrap(), b"unattributed");
}

#[cfg(not(mobile))]
#[test]
fn diagnosis_boot_direct_connection_isolates_configs_and_preserves_unattributed_drafts() {
    use crate::platform::storage::{
        Store,
        windows::{Start, Window, policy},
    };

    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let mut env = remote_connection_env(home);
    let base = "HTTPS://EXAMPLE.TEST";
    let connected = codenomad_client::http::endpoint(base).unwrap();
    let legacy = config::standalone_state_directory_with_env(base, home, &env).unwrap();
    env.insert("RUNE_BACKEND".into(), base.into());
    let resolve = |config: &str| {
        let mut env = env.clone();
        env.insert("CLI_CONFIG".into(), config.into());
        let profile = config::standalone_state_directory_with_env(base, home, &env).unwrap();
        let remote = config::standalone_state_directory_with_env(&connected, home, &env).unwrap();
        assert_eq!(profile, remote);
        profile
    };
    let open = |directory: PathBuf, save: Option<&[u8]>| {
        let window = Window::open(directory, Start::Ordinary).unwrap().unwrap();
        assert!(window.is_main());
        crate::platform::block_on(async {
            let store = Store::open_window(
                window.storage.clone(),
                window.profile.clone(),
                window.leads_profile,
                window.is_main(),
            )
            .await
            .unwrap();
            let before = store.load_file_drafts().await.unwrap();
            if let Some(bytes) = save {
                assert!(store.start_file_drafts_save(bytes.to_vec()).await.unwrap());
            }
            before
        })
    };

    // Both the old registry and its matching policy are inside this same directory.
    let old = br#"[["srv","project","/project","a.txt",null,"legacy",null]]"#;
    let a = br#"[["srv","project","/project","a.txt",null,"draft A",null]]"#;
    let b = br#"[["srv","project","/project","a.txt",null,"draft B",null]]"#;
    assert_eq!(open(legacy.clone(), Some(old)), None);
    let generation = policy(&legacy).unwrap().generation;
    assert_eq!(
        fs::read(legacy.join("window-policy.json")).unwrap(),
        generation.as_bytes()
    );
    assert_eq!(open(resolve(""), None), None);
    assert_eq!(open(resolve("a"), Some(a)), None);
    assert_eq!(open(resolve("b"), Some(b)), None);
    assert_eq!(
        open(resolve("~/a/config.json"), None).as_deref(),
        Some(a.as_slice())
    );
    assert_eq!(open(resolve("b"), None).as_deref(), Some(b.as_slice()));
    assert_eq!(policy(&legacy).unwrap().generation, generation);
    assert_eq!(open(legacy, None).as_deref(), Some(old.as_slice()));
}

#[cfg(not(mobile))]
#[test]
fn diagnosis_boot_direct_connection_reopens_with_or_without_default_port() {
    use crate::platform::storage::{
        Store,
        windows::{Start, Window},
    };

    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let mut env = remote_connection_env(home);
    let draft = br#"[["srv","project","/project","a.txt",null,"draft",null]]"#;
    let mut open = |address: &str, save: bool| {
        env.insert("RUNE_BACKEND".into(), address.into());
        let profile = config::standalone_state_directory_with_env(address, home, &env).unwrap();
        let window = Window::open(profile, Start::Ordinary).unwrap().unwrap();
        let connected = codenomad_client::http::endpoint(address).unwrap();
        let remote = config::standalone_state_directory_with_env(&connected, home, &env).unwrap();
        crate::platform::block_on(async {
            let store = Store::open_window(
                remote,
                window.profile.clone(),
                window.leads_profile,
                window.is_main(),
            )
            .await
            .unwrap();
            if save {
                assert!(store.start_file_drafts_save(draft.to_vec()).await.unwrap());
            }
            store.load_file_drafts().await.unwrap()
        })
    };
    assert_eq!(open("https://example.test:443", true), Some(draft.to_vec()));
    assert_eq!(open("https://example.test:8443", false), None);
    assert_eq!(open("https://example.test/", false), Some(draft.to_vec()));
}

#[cfg(not(mobile))]
#[test]
fn diagnosis_boot_manual_connection_restores_secondary_first_remote_draft() {
    secondary_remote_draft(false);
}

#[cfg(not(mobile))]
#[test]
fn diagnosis_boot_manual_connection_restores_owned_secondary_under_foreign_legacy_root() {
    secondary_remote_draft(true);
}

#[cfg(not(mobile))]
fn secondary_remote_draft(foreign_root: bool) {
    use crate::platform::storage::{
        Store,
        windows::{Start, Window},
    };

    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let mut env = remote_connection_env(home);
    let base = "https://example.test/";
    let legacy = config::standalone_state_directory_with_env(base, home, &env).unwrap();
    let profile = |env: &_| {
        LaunchConfig::desktop_with_env(home.join(config::SERVER_BINARY_NAME), home, env)
            .unwrap()
            .state_directory()
            .unwrap()
    };
    let draft = br#"[["srv","project","/project","a.txt",null,"secondary",null]]"#;
    let foreign = br#"[["srv","project","/project","a.txt",null,"foreign",null]]"#;
    if foreign_root {
        let main = Window::open(profile(&env), Start::Ordinary)
            .unwrap()
            .unwrap();
        crate::platform::block_on(async {
            let store = Store::open_window(legacy.clone(), main.profile.clone(), true, true)
                .await
                .unwrap();
            store.save_file_drafts(foreign).unwrap();
        });
        env.insert("CLI_CONFIG".into(), "custom".into());
    }
    let desktop = profile(&env);
    let open = |start: Start<'_>| Window::open(desktop.clone(), start).unwrap().unwrap();
    let connect = |window: &Window, seed: bool| {
        let relative = window.storage.strip_prefix(&window.profile).unwrap();
        let remote = if seed && foreign_root {
            legacy.clone()
        } else {
            config::standalone_window_directory_with_env(base, home, &env, relative).unwrap()
        };
        let path = if window.is_main() {
            remote
        } else {
            remote.join(window.storage.file_name().unwrap())
        };
        crate::platform::block_on(async {
            let store = Store::open_window(
                path,
                window.profile.clone(),
                window.leads_profile,
                window.is_main(),
            )
            .await
            .unwrap();
            if seed {
                assert!(store.start_file_drafts_save(draft.to_vec()).await.unwrap());
            }
            store.load_file_drafts().await.unwrap()
        })
    };
    let main = open(Start::Ordinary);
    let child = open(Start::New);
    assert!(!child.is_main());
    assert_eq!(connect(&child, true), Some(draft.to_vec()));
    drop((child, main));

    let main = open(Start::Ordinary);
    assert_eq!(main.children.len(), 1);
    let args = [main.child_arg(&main.children[0])];
    let restored = open(Start::from_args(&args).unwrap());
    assert!(restored.restore_child);
    assert_eq!(connect(&main, false), None);
    assert_eq!(connect(&restored, false), Some(draft.to_vec()));
    if foreign_root {
        assert_eq!(
            fs::read(legacy.join("workspace-file-drafts.json")).unwrap(),
            foreign
        );
    }
}

#[cfg(not(mobile))]
#[test]
fn audit_host_final_edited_backend_keeps_direct_drafts_and_each_launch_registry_separate() {
    use crate::platform::storage::{
        Store,
        windows::{Start, Window},
    };

    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let mut env = remote_connection_env(home);
    let b = "https://b.test/";
    let mut connect = |launch: &str, save: Option<&[u8]>| {
        env.insert("RUNE_BACKEND".into(), launch.into());
        let profile = config::standalone_state_directory_with_env(launch, home, &env).unwrap();
        let window = Window::open(profile, Start::Ordinary).unwrap().unwrap();
        let remote = config::standalone_state_directory_with_env(b, home, &env).unwrap();
        crate::platform::block_on(async {
            let store = Store::open_window(
                remote,
                window.profile.clone(),
                window.leads_profile,
                window.is_main(),
            )
            .await
            .unwrap();
            let before = store.load_file_drafts().await.unwrap();
            if let Some(bytes) = save {
                assert!(store.start_file_drafts_save(bytes.to_vec()).await.unwrap());
            }
            before
        })
    };
    let direct = br#"[["srv","project","/project","a.txt",null,"direct B",null]]"#;
    let edited = br#"[["srv","project","/project","a.txt",null,"A to B",null]]"#;
    assert_eq!(connect(b, Some(direct)), None);
    assert_eq!(connect("https://a.test:443", Some(edited)), None);
    assert_eq!(connect("https://c.test/", None), None);
    assert_eq!(connect(b, None).as_deref(), Some(direct.as_slice()));
    assert_eq!(
        connect("https://a.test/", None).as_deref(),
        Some(edited.as_slice())
    );
}

#[cfg(not(mobile))]
#[test]
fn audit_host_final_manual_drafts_survive_repair_of_unreadable_restore_preference() {
    use crate::platform::storage::{
        Store,
        windows::{Start, Window},
    };

    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let env = remote_connection_env(home);
    let profile = LaunchConfig::desktop_with_env(home.join(config::SERVER_BINARY_NAME), home, &env)
        .unwrap()
        .state_directory()
        .unwrap();
    let draft = br#"[["srv","project","/project","a.txt",null,"keep",null]]"#;
    let open = || {
        let window = Window::open(profile.clone(), Start::Ordinary)
            .unwrap()
            .unwrap();
        let remote = config::standalone_state_directory_with_env("https://b.test/", home, &env)
            .expect("manual connection must retain storage for preference repair");
        let store = crate::platform::block_on(Store::open_window(
            remote,
            window.profile.clone(),
            window.leads_profile,
            window.is_main(),
        ))
        .unwrap();
        (window, store)
    };

    {
        let (_window, store) = open();
        assert!(crate::platform::block_on(store.start_file_drafts_save(draft.to_vec())).unwrap());
    }
    fs::write(profile.join("restore-enabled.json"), b"{bad").unwrap();
    let (_window, store) = open();
    crate::platform::block_on(async {
        assert!(store.restore_enabled().await.is_err());
        assert!(store.set_restore_enabled(true).await.unwrap());
        assert!(store.restore_enabled().await.unwrap());
        assert_eq!(
            store.load_file_drafts().await.unwrap().as_deref(),
            Some(draft.as_slice())
        );
    });
}
