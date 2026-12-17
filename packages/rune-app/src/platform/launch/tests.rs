use super::eligible_for_takeover_coordinator;
use super::scope::{ScopeInputs, resolve_scope_id};
use serde_json::json;

#[test]
fn scope_id_normalizes_paths_lexically_and_prevents_field_collisions() {
    let base = resolve_scope_id(ScopeInputs::default()).unwrap();
    assert_eq!(
        resolve_scope_id(ScopeInputs {
            profile: Some("default"),
            ..Default::default()
        })
        .as_deref(),
        Some(base.as_str())
    );
    assert_eq!(
        resolve_scope_id(ScopeInputs {
            profile: Some("STABLE"),
            ..Default::default()
        })
        .as_deref(),
        Some(base.as_str())
    );

    // Non-existent path spellings and extended \\?\ prefixes resolve identically.
    let root_a = resolve_scope_id(ScopeInputs {
        profile: Some("trial-alpha"),
        host_root: Some(r"D:\Tmp\NonExistent\Root\"),
        ..Default::default()
    })
    .unwrap();
    let root_a_extended = resolve_scope_id(ScopeInputs {
        profile: Some("trial-alpha"),
        host_root: Some(r"\\?\d:/tmp/sub/../nonexistent/root"),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(root_a, root_a_extended);

    // Extended UNC prefix \\?\UNC\server\share matches \\server\share.
    let unc_plain = resolve_scope_id(ScopeInputs {
        host_root: Some(r"\\Server\Share\Profile"),
        ..Default::default()
    })
    .unwrap();
    let unc_extended = resolve_scope_id(ScopeInputs {
        host_root: Some(r"\\?\UNC\server\share\sub\..\profile\"),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(unc_plain, unc_extended);

    // Non-ASCII paths whose byte 8 falls inside a multi-byte UTF-8 character never panic.
    let accented = resolve_scope_id(ScopeInputs {
        state_dir: Some(r"D:\Tempé\state"),
        ..Default::default()
    })
    .unwrap();
    let cjk = resolve_scope_id(ScopeInputs {
        state_dir: Some(r"C:\日本語\root"),
        ..Default::default()
    })
    .unwrap();
    assert_ne!(accented, cjk);

    // Distinct roots and distinct RUNE_BACKEND targets produce distinct scopes.
    let root_b = resolve_scope_id(ScopeInputs {
        profile: Some("trial-alpha"),
        host_root: Some(r"D:\Tmp\NonExistent\Other"),
        ..Default::default()
    })
    .unwrap();
    assert_ne!(root_a, root_b);

    let backend_a = resolve_scope_id(ScopeInputs {
        backend: Some("http://127.0.0.1:3001/"),
        ..Default::default()
    })
    .unwrap();
    let backend_b = resolve_scope_id(ScopeInputs {
        backend: Some("http://127.0.0.1:3002"),
        ..Default::default()
    })
    .unwrap();
    assert_ne!(backend_a, backend_b);
    assert_ne!(backend_a, base);

    // A crafted profile name mimicking a digest suffix never collides with a rooted profile.
    let crafted = format!("trial-alpha.{}", &root_a[1..17]);
    let forged = resolve_scope_id(ScopeInputs {
        profile: Some(&crafted),
        ..Default::default()
    })
    .unwrap();
    assert_ne!(forged, root_a);
}

#[test]
fn new_window_skips_handoff_but_retains_owner_scope_for_takeover() {
    let mut state = crate::init();
    crate::settings::fixture_config(
        &mut state,
        "http://127.0.0.1:9898/",
        json!({"focusExistingWindowOnSecondLaunch": true}),
    );
    assert!(crate::should_focus_existing(&state));
    let usual_scope = resolve_scope_id(ScopeInputs::default()).unwrap();
    let args = vec!["--new-window".into()];
    assert!(
        resolve_scope_id(ScopeInputs {
            args: &args,
            ..Default::default()
        })
        .is_none(),
        "--new-window must bypass pre-launch focus handoff"
    );
    assert_eq!(
        resolve_scope_id(ScopeInputs {
            args: &args,
            allow_new_window: true,
            ..Default::default()
        }),
        Some(usual_scope),
        "--new-window must still register as a takeover owner"
    );
}

#[test]
fn coordination_bypasses_probes_headless_disabled_and_invalid_profiles() {
    for flag in [
        "--probe-window",
        "--gallery-shell",
        "--scene=synthetic",
        "--test-support-info",
    ] {
        let args = vec![flag.into()];
        assert!(
            resolve_scope_id(ScopeInputs {
                args: &args,
                allow_new_window: true,
                ..Default::default()
            })
            .is_none()
        );
    }
    assert!(
        resolve_scope_id(ScopeInputs {
            allow_new_window: true,
            headless: true,
            ..Default::default()
        })
        .is_none()
    );
    assert!(
        resolve_scope_id(ScopeInputs {
            allow_new_window: true,
            disabled: true,
            ..Default::default()
        })
        .is_none()
    );
    assert!(
        resolve_scope_id(ScopeInputs {
            allow_new_window: true,
            direct_scoped: true,
            ..Default::default()
        })
        .is_none()
    );
    assert!(
        resolve_scope_id(ScopeInputs {
            allow_new_window: true,
            profile: Some("../bad"),
            ..Default::default()
        })
        .is_none()
    );
}

#[test]
fn focus_existing_requires_confirmed_true_on_local_window() {
    let mut s = crate::init();
    assert!(!crate::should_focus_existing(&s));

    crate::settings::fixture_config(
        &mut s,
        "http://127.0.0.1:9898/",
        json!({"focusExistingWindowOnSecondLaunch": true}),
    );
    assert!(crate::should_focus_existing(&s));

    crate::settings::fixture_config(
        &mut s,
        "https://remote.example.com:9898/",
        json!({"focusExistingWindowOnSecondLaunch": true}),
    );
    assert!(!crate::should_focus_existing(&s));

    crate::settings::fixture_config(
        &mut s,
        "http://127.0.0.1:9898/",
        json!({"focusExistingWindowOnSecondLaunch": false}),
    );
    assert!(!crate::should_focus_existing(&s));

    // An attached M1 secondary window must never claim focus or coordinator takeover.
    #[cfg(not(mobile))]
    {
        s.screen = crate::Screen::Launcher(Box::new(crate::launcher::Launcher::new(
            std::sync::Arc::new(|| {}),
        )));
        if let Some(launcher) = s.screen.launcher_mut() {
            launcher.set_fixture_host(crate::platform::LocalHost::attached(None));
        }
        crate::settings::fixture_config(
            &mut s,
            "http://127.0.0.1:9898/",
            json!({"focusExistingWindowOnSecondLaunch": true}),
        );
        assert!(!crate::should_focus_existing(&s));
        assert!(!eligible_for_takeover_coordinator(&s, false));
        assert!(!eligible_for_takeover_coordinator(&s, true));
    }

    // Desktop-managed windows without an owned server (failed boot or switched to remote)
    // must never hijack the desktop profile coordinator, whereas settled non-desktop windows may.
    let mut unowned = crate::init();
    assert!(!eligible_for_takeover_coordinator(&unowned, true));
    assert!(eligible_for_takeover_coordinator(&unowned, false));
    crate::settings::fixture_config(
        &mut unowned,
        "https://remote.example.com:9898/",
        json!({"focusExistingWindowOnSecondLaunch": true}),
    );
    assert!(!eligible_for_takeover_coordinator(&unowned, true));
    assert!(eligible_for_takeover_coordinator(&unowned, false));
}

#[test]
fn scope_id_aligns_with_update_channel_and_cli_config() {
    let home = Some(r"C:\Users\Alice");
    let base = resolve_scope_id(ScopeInputs {
        home,
        ..Default::default()
    })
    .unwrap();

    // CODENOMAD_UPDATE_CHANNEL acts as desktop profile fallback and matches CODENOMAD_PROFILE.
    let dev_profile = resolve_scope_id(ScopeInputs {
        profile: Some("dev"),
        home,
        ..Default::default()
    })
    .unwrap();
    let dev_channel = resolve_scope_id(ScopeInputs {
        update_channel: Some("DEV"),
        home,
        ..Default::default()
    })
    .unwrap();
    assert_eq!(dev_profile, dev_channel);
    assert_ne!(dev_channel, base);
    assert_eq!(
        resolve_scope_id(ScopeInputs {
            update_channel: Some("stable"),
            home,
            ..Default::default()
        })
        .as_deref(),
        Some(base.as_str())
    );
    assert_eq!(
        resolve_scope_id(ScopeInputs {
            profile: Some("   "),
            update_channel: Some("dev"),
            home,
            ..Default::default()
        })
        .as_deref(),
        Some(dev_profile.as_str())
    );
    let beta_override = resolve_scope_id(ScopeInputs {
        profile: Some("beta"),
        update_channel: Some("dev"),
        home,
        ..Default::default()
    })
    .unwrap();
    assert_ne!(beta_override, dev_profile);
    assert!(
        resolve_scope_id(ScopeInputs {
            update_channel: Some("../bad"),
            home,
            ..Default::default()
        })
        .is_none()
    );

    // Explicit CLI_CONFIG pointing at the default config collapses to the default scope.
    for default_spelling in [
        "~/.config/codenomad",
        r"~\.config\codenomad\config.yaml",
        r"C:\Users\Alice\.config\codenomad\config.json",
        r"\\?\c:/users/alice/.config/codenomad/sub/../config.yaml",
    ] {
        assert_eq!(
            resolve_scope_id(ScopeInputs {
                cli_config: Some(default_spelling),
                home,
                ..Default::default()
            })
            .as_deref(),
            Some(base.as_str()),
            "{default_spelling}"
        );
    }

    // Distinct CLI_CONFIG directories isolate scopes while equivalent spellings share one scope.
    let work_dir = resolve_scope_id(ScopeInputs {
        cli_config: Some(r"D:\Work"),
        home,
        ..Default::default()
    })
    .unwrap();
    assert_ne!(work_dir, base);
    for equivalent in [
        r"D:\Work\",
        r"d:/work/config.yaml",
        r"D:\Work\config.json",
        r"\\?\D:\Work\nested\..\config.yaml",
    ] {
        assert_eq!(
            resolve_scope_id(ScopeInputs {
                cli_config: Some(equivalent),
                home,
                ..Default::default()
            })
            .as_deref(),
            Some(work_dir.as_str()),
            "{equivalent}"
        );
    }
    assert_eq!(
        resolve_scope_id(ScopeInputs {
            cli_config: Some(r".\Work"),
            cwd: Some(r"D:\"),
            home,
            ..Default::default()
        })
        .as_deref(),
        Some(work_dir.as_str())
    );
    let custom_yml = resolve_scope_id(ScopeInputs {
        cli_config: Some(r"D:\Work\custom.yml"),
        home,
        ..Default::default()
    })
    .unwrap();
    assert_ne!(custom_yml, work_dir);

    // Unanchored relative/tilde or drive-relative CLI_CONFIG fails closed.
    for bad in ["relative/config.yaml", "~/custom", "C:work"] {
        assert!(
            resolve_scope_id(ScopeInputs {
                cli_config: Some(bad),
                ..Default::default()
            })
            .is_none(),
            "{bad}"
        );
    }

    // Isolated trial roots ignore desktop-only CODENOMAD_UPDATE_CHANNEL and CLI_CONFIG.
    let trial_plain = resolve_scope_id(ScopeInputs {
        profile: Some("trial-a"),
        host_root: Some(r"D:\Tmp\TrialA"),
        home,
        ..Default::default()
    })
    .unwrap();
    let trial_with_desktop_env = resolve_scope_id(ScopeInputs {
        profile: Some("trial-a"),
        update_channel: Some("../ignored"),
        cli_config: Some(r"D:\Other"),
        host_root: Some(r"D:\Tmp\TrialA"),
        home,
        ..Default::default()
    })
    .unwrap();
    assert_eq!(trial_plain, trial_with_desktop_env);
}
