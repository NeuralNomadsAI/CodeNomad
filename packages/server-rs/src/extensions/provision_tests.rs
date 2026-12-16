use super::*;

fn scratch() -> PathBuf {
    let dir = crate::shared::test_dir("provision");
    fs::create_dir_all(dir.join("profile").join("opencode")).unwrap();
    dir
}
fn paths(dir: &Path) -> Paths {
    namespace(dir.join("profile").join("opencode").to_str().unwrap()).unwrap()
}
const A: &[u8] =
    b"// CodeNomad plugin IDs: [\"codenomad\",\"codenomad.missions\"]\nexport const desktopPlugin = () => ({})\nexport const missionsPlugin = () => ({})\n";
const B: &[u8] =
    b"// CodeNomad plugin IDs: [\"codenomad\",\"codenomad.missions\"]\nexport const desktopPlugin = () => ({})\nexport const missionsPlugin = () => ({})\n// 2\n";

#[test]
fn namespace_is_a_hashed_sibling_of_the_discovery_root() {
    let dir = scratch();
    let p = paths(&dir);
    let identity = p.config.to_string_lossy().into_owned();
    let identity = if cfg!(windows) { identity.to_lowercase() } else { identity };
    assert_eq!(p.data, dir.join("profile").join(".codenomad").join(artifact::sha256_hex(identity.as_bytes())));
    assert!(namespace("relative/opencode").is_err());
    let root = if cfg!(windows) { "C:\\" } else { "/" };
    assert!(namespace(root).is_err());
    if cfg!(windows) {
        assert_eq!(
            namespace("C:/Users/x//cfg/./opencode").unwrap().config,
            PathBuf::from("C:\\Users\\x\\cfg\\opencode")
        );
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn install_update_and_rollback_keep_payloads_and_move_the_shim() {
    let dir = scratch();
    let p = paths(&dir);
    let first = install("codenomad", A, None, &p, "").unwrap();
    assert_eq!(first.entry, p.config.join("plugins").join("codenomad.ts"));
    let payload_a = p.data.join("codenomad").join(format!("{}.mjs", artifact::sha256_hex(A)));
    assert_eq!(fs::read(&payload_a).unwrap(), A);
    let shim = fs::read_to_string(&first.entry).unwrap();
    let url = reqwest::Url::from_file_path(&payload_a).unwrap();
    let leases = p.data.join("codenomad").join("presence");
    assert_eq!(
        shim,
        format!(
            "// Managed by CodeNomad: codenomad lifecycle v1\nimport {{ desktopPlugin }} from {}\nexport default desktopPlugin({})\n",
            json!(url.as_str()),
            json!(leases)
        )
    );
    assert!(first.lease.is_file() && first.lease.starts_with(&leases));
    // Same bytes: shim untouched, a second backend lease.
    let modified = fs::metadata(&first.entry).unwrap().modified().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(30));
    let again = install("codenomad", A, None, &p, "").unwrap();
    assert_eq!(fs::metadata(&first.entry).unwrap().modified().unwrap(), modified);
    assert_ne!(again.lease, first.lease);
    // Update: new payload, old one retained for running copies.
    let next = install("codenomad", B, None, &p, "").unwrap();
    assert!(payload_a.is_file());
    assert!(fs::read_to_string(&next.entry).unwrap().contains(&artifact::sha256_hex(B)));
    // Rollback: back to the first payload, nothing removed.
    install("codenomad", A, None, &p, "").unwrap();
    assert_eq!(fs::read_to_string(&first.entry).unwrap(), shim);
    dispose(&[first.clone(), again, next]);
    assert!(!first.lease.exists());
    assert!(payload_a.is_file());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn damaged_payloads_are_replaced_and_foreign_entries_refused() {
    let dir = scratch();
    let p = paths(&dir);
    let folder = p.data.join("codenomad");
    fs::create_dir_all(&folder).unwrap();
    let payload = folder.join(format!("{}.mjs", artifact::sha256_hex(A)));
    fs::write(&payload, &A[..10]).unwrap();
    install("codenomad", A, None, &p, "").unwrap();
    assert_eq!(fs::read(&payload).unwrap(), A);
    fs::write(&payload, [A, b"x"].concat()).unwrap();
    install("codenomad", A, None, &p, "").unwrap();
    assert_eq!(fs::read(&payload).unwrap(), A);
    // A directory at the payload name is refused and never removed.
    let b_payload = folder.join(format!("{}.mjs", artifact::sha256_hex(B)));
    fs::create_dir_all(b_payload.join("keep")).unwrap();
    let error = install("codenomad", B, None, &p, "").unwrap_err().to_string();
    assert!(error.contains("never removes"), "{error}");
    assert!(b_payload.join("keep").is_dir());
    // A user's own entry is never replaced.
    let entry = p.config.join("plugins").join("codenomad-missions.ts");
    fs::write(&entry, "export default {}\n").unwrap();
    let error = install("missions", A, Some(b"provider"), &p, "").unwrap_err().to_string();
    assert!(error.contains("not managed by CodeNomad"), "{error}");
    assert_eq!(fs::read_to_string(&entry).unwrap(), "export default {}\n");
    fs::remove_dir_all(dir).unwrap();
}

#[cfg(unix)]
#[test]
fn a_link_at_the_payload_name_is_replaced_not_followed() {
    let dir = scratch();
    let p = paths(&dir);
    let folder = p.data.join("codenomad");
    fs::create_dir_all(&folder).unwrap();
    let target = dir.join("target.mjs");
    fs::write(&target, b"outside").unwrap();
    let payload = folder.join(format!("{}.mjs", artifact::sha256_hex(A)));
    std::os::unix::fs::symlink(&target, &payload).unwrap();
    install("codenomad", A, None, &p, "").unwrap();
    assert!(!fs::symlink_metadata(&payload).unwrap().file_type().is_symlink());
    assert_eq!(fs::read(&target).unwrap(), b"outside");
    fs::remove_dir_all(dir).unwrap();
}

/// Profile for `install-compare-tranche11.mjs` (TS reference on the same root):
/// `CNRS_PROVISION_FIXTURE=<dir> CNRS_PLUGIN_ASSETS=<payloads> cargo test -- --ignored ts_comparison`.
#[test]
#[ignore]
fn ts_comparison_fixture() {
    let dir = PathBuf::from(crate::bench::provision_fixture().expect("CNRS_PROVISION_FIXTURE"));
    let root = dir.join("pro fïle #%").join("opencode");
    fs::create_dir_all(&root).unwrap();
    let p = namespace(root.to_str().unwrap()).unwrap();
    for feature in FEATURES {
        let (bundle, provider) = payloads(feature).unwrap();
        install(feature, &bundle, provider.as_deref(), &p, "").map(|i| dispose(&[i])).unwrap();
    }
    println!("{}", root.display());
}

#[test]
fn codenomad_and_missions_share_one_bundle_and_missions_retains_outside_storage() {
    let dir = scratch();
    let p = paths(&dir);
    let desktop = install("codenomad", A, None, &p, "").unwrap();
    let missions = install("missions", A, Some(b"provider"), &p, "").unwrap();
    let desktop_shim = fs::read_to_string(&desktop.entry).unwrap();
    let missions_shim = fs::read_to_string(&missions.entry).unwrap();

    let shared_bundle = p.data.join("codenomad").join(format!("{}.mjs", artifact::sha256_hex(A)));
    let shared_url = reqwest::Url::from_file_path(&shared_bundle).unwrap();
    assert!(desktop_shim.contains(&format!("import {{ desktopPlugin }} from {}", json!(shared_url.as_str()))));
    assert!(missions_shim.contains(&format!("import {{ missionsPlugin }} from {}", json!(shared_url.as_str()))));

    let missions_folder = p.data.join("missions");
    let artifacts = json!({
        "provider": {
            "file": missions_folder.join(format!("{}.provider.mjs", artifact::sha256_hex(b"provider"))),
            "sha256": artifact::sha256_hex(b"provider"),
        },
        "runtime": {
            "file": shared_bundle,
            "sha256": artifact::sha256_hex(A),
        },
    });
    assert!(missions_shim.ends_with(&format!(", {artifacts})\n")), "{missions_shim}");
    assert!(parse_entry("missions", &missions_shim).unwrap().is_some());
    assert!(parse_entry("codenomad", &desktop_shim).unwrap().is_some());
    assert!(desktop.lease.starts_with(p.data.join("codenomad").join("presence")));
    assert!(missions.lease.starts_with(missions_folder.join("presence")));

    // Older outside-root storage (legacy `desktopPlugin` import from `<elsewhere>/missions/<sha>.mjs`)
    // is retained on upgrade and its presence kept, first ours.
    let elsewhere = dir.join("older").join("missions");
    fs::create_dir_all(elsewhere.join("presence")).unwrap();
    let old = elsewhere.join(format!("{}.mjs", artifact::sha256_hex(A)));
    fs::write(&old, A).unwrap();
    let legacy = format!(
        "{}import {{ desktopPlugin }} from {}\nexport default desktopPlugin({})\n",
        marker("missions"),
        json!(reqwest::Url::from_file_path(&old).unwrap().as_str()),
        json!(elsewhere.join("presence"))
    );
    fs::write(&missions.entry, &legacy).unwrap();
    let kept = install("missions", B, Some(b"provider"), &p, "").unwrap();
    assert!(kept.lease.starts_with(elsewhere.join("presence")));
    let kept_shim = fs::read_to_string(&kept.entry).unwrap();
    assert!(kept_shim.contains("import { missionsPlugin }"));
    assert!(kept_shim.contains(&json!(elsewhere.join("presence")).to_string()));
    assert!(parse_entry("missions", &kept_shim).unwrap().is_some());

    // Invalid generated shapes fail closed.
    assert!(parse_entry("missions", &format!("{}import x\n", marker("missions"))).is_err());
    assert!(
        parse_entry(
            "codenomad",
            &format!(
                "{}import {{ missionsPlugin }} from {}\nexport default missionsPlugin({})\n",
                marker("codenomad"),
                json!(shared_url.as_str()),
                json!(p.data.join("codenomad").join("presence"))
            )
        )
        .is_err()
    );
    // Legacy `desktopPlugin` import for `missions` must never accept the shared `codenomad` bundle dir.
    assert!(
        parse_entry(
            "missions",
            &format!(
                "{}import {{ desktopPlugin }} from {}\nexport default desktopPlugin({})\n",
                marker("missions"),
                json!(shared_url.as_str()),
                json!(missions_folder.join("presence"))
            )
        )
        .is_err()
    );
    dispose(&[desktop, missions, kept]);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn installing_codenomad_retires_legacy_managed_shims_and_preserves_foreign_files() {
    let dir = scratch();
    let p = paths(&dir);
    let plugins = p.config.join("plugins");
    fs::create_dir_all(&plugins).unwrap();

    // Seed all three legacy managed shims (session-pruning, automation, memory).
    for legacy in ["session-pruning", "automation", "memory"] {
        let folder = p.data.join(legacy);
        let presence = folder.join("presence");
        fs::create_dir_all(&presence).unwrap();
        let payload = folder.join(format!("{}.mjs", artifact::sha256_hex(A)));
        fs::write(&payload, A).unwrap();
        let shim = format!(
            "{}import {{ desktopPlugin }} from {}\nexport default desktopPlugin({})\n",
            marker(legacy),
            json!(reqwest::Url::from_file_path(&payload).unwrap().as_str()),
            json!(presence)
        );
        fs::write(plugins.join(format!("codenomad-{legacy}.ts")), shim).unwrap();
    }

    let installed = install("codenomad", A, None, &p, &lease_request("automation", true)).unwrap();
    assert!(plugins.join("codenomad.ts").is_file());
    for legacy in ["session-pruning", "automation", "memory"] {
        assert!(!plugins.join(format!("codenomad-{legacy}.ts")).exists(), "legacy {legacy} shim should be retired");
    }
    assert_eq!(fs::read_to_string(&installed.lease).unwrap(), "{\"version\":1,\"automation\":true}");
    dispose(&[installed]);

    // Pre-lifecycle automation re-export is also retired cleanly.
    let legacy_auto = plugins.join("codenomad-automation.ts");
    let server = if cfg!(windows) {
        "file:///C:/Program%20Files/CodeNomad/resources/server/dist/opencode/automation-plugin.js"
    } else {
        "file:///opt/codenomad/server/dist/opencode/automation-plugin.js"
    };
    fs::write(&legacy_auto, format!("export {{ default }} from {}\n", json!(server))).unwrap();
    assert!(legacy_automation(&fs::read_to_string(&legacy_auto).unwrap()));
    let installed = install("codenomad", A, None, &p, "").unwrap();
    assert!(!legacy_auto.exists());
    dispose(&[installed]);

    // Foreign / user-authored files at legacy shim names are never deleted.
    let foreign_pruning = plugins.join("codenomad-session-pruning.ts");
    let foreign_auto = plugins.join("codenomad-automation.ts");
    let foreign_memory = plugins.join("codenomad-memory.ts");
    fs::write(&foreign_pruning, "export default { id: 'user-pruning' }\n").unwrap();
    fs::write(&foreign_auto, "export { default } from \"file:///tmp/elsewhere/automation-plugin.js\"\n").unwrap();
    fs::write(&foreign_memory, "// Managed by CodeNomad: memory lifecycle v1\n// user modified\n").unwrap();
    assert!(!legacy_automation("export { default } from \"https://x/server/dist/opencode/automation-plugin.js\""));

    let installed = install("codenomad", A, None, &p, "").unwrap();
    assert_eq!(fs::read_to_string(&foreign_pruning).unwrap(), "export default { id: 'user-pruning' }\n");
    assert_eq!(
        fs::read_to_string(&foreign_auto).unwrap(),
        "export { default } from \"file:///tmp/elsewhere/automation-plugin.js\"\n"
    );
    assert_eq!(
        fs::read_to_string(&foreign_memory).unwrap(),
        "// Managed by CodeNomad: memory lifecycle v1\n// user modified\n"
    );
    dispose(&[installed]);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn packaged_plugins_beside_the_binary_come_first() {
    let dir = scratch();
    assert_eq!(plugin_folder(&dir), dir.join("plugins"));
    fs::create_dir_all(dir.join("dist").join("plugins")).unwrap();
    assert_eq!(plugin_folder(&dir), dir.join("dist").join("plugins"));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn macos_bundle_plugins_resolve_from_resources_before_exe_dir_fallbacks() {
    let dir = scratch();
    let app = dir.join("CodeNomad Rune.app");
    let macos = app.join("Contents").join("MacOS");
    let resources_plugins = app.join("Contents").join("Resources").join("plugins");
    let macos_dist_plugins = macos.join("dist").join("plugins");
    let macos_plugins = macos.join("plugins");
    fs::create_dir_all(&macos).unwrap();

    assert_eq!(
        plugin_folder_candidates(&macos),
        vec![resources_plugins.clone(), macos_dist_plugins.clone(), macos_plugins.clone()]
    );
    assert_eq!(plugin_folder(&macos), resources_plugins);

    // Fallback beside the binary still works when Resources/plugins is absent.
    fs::create_dir_all(&macos_plugins).unwrap();
    assert_eq!(plugin_folder(&macos), macos_plugins);

    fs::create_dir_all(&macos_dist_plugins).unwrap();
    assert_eq!(plugin_folder(&macos), macos_dist_plugins);

    // Contents/Resources/plugins takes priority once present.
    fs::create_dir_all(&resources_plugins).unwrap();
    assert_eq!(plugin_folder(&macos), resources_plugins);

    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn missions_provisions_without_optional_provider_and_parses_runtime_only_artifacts() {
    let dir = scratch();
    let p = paths(&dir);
    let installed = install("missions", A, None, &p, "").unwrap();
    assert!(installed.provider.is_none());
    let shim = fs::read_to_string(&installed.entry).unwrap();
    assert!(!shim.contains(".provider.mjs"), "{shim}");
    assert!(parse_entry("missions", &shim).unwrap().is_some());

    let shared_bundle = p.data.join("codenomad").join(format!("{}.mjs", artifact::sha256_hex(A)));
    let folder = p.data.join("missions");
    let runtime_only = json!({"runtime":{"file":shared_bundle,"sha256":artifact::sha256_hex(A)}});
    let runtime_shim = format!(
        "{}import {{ missionsPlugin }} from {}\nexport default missionsPlugin({}, {runtime_only})\n",
        marker("missions"),
        json!(reqwest::Url::from_file_path(&shared_bundle).unwrap().as_str()),
        json!(folder.join("presence"))
    );
    assert!(parse_entry("missions", &runtime_shim).unwrap().is_some());
    dispose(&[installed]);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn check_ready_marker_verifies_bundle_sha256_attestation_and_nudge_preserves_shim() {
    let dir = scratch();
    let p = paths(&dir);
    let installed = install("codenomad", A, None, &p, "").unwrap();
    let expected = installed.sha256.clone();
    let other = artifact::sha256_hex(b"other bundle");

    assert_eq!(check_ready_marker(&installed.lease, &expected), ReadyState::Missing);

    let marker = ready_marker(&installed.lease);
    fs::write(&marker, b"").unwrap();
    assert_eq!(check_ready_marker(&installed.lease, &expected), ReadyState::Stale(None));

    fs::write(&marker, json!({"version": 1, "sha256": other}).to_string()).unwrap();
    assert_eq!(check_ready_marker(&installed.lease, &expected), ReadyState::Stale(Some(other)));

    fs::write(&marker, json!({"version": 1, "sha256": expected}).to_string()).unwrap();
    assert_eq!(check_ready_marker(&installed.lease, &expected), ReadyState::Matching);

    let before = fs::read_to_string(&installed.entry).unwrap();
    installed.nudge_shim().unwrap();
    assert_eq!(fs::read_to_string(&installed.entry).unwrap(), before);

    dispose(&[installed]);
    fs::remove_dir_all(dir).unwrap();
}
