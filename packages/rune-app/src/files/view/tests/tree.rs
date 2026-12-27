use super::*;

#[test]
fn collapsed_ancestor_hides_retry_and_fences_its_late_activation() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let mut ui = http.ui(Store::default(), "files-hidden-retry");
        let folder = |name: &str, path: &str| Entry {
            name: name.into(),
            path: path.into(),
            kind: EntryKind::Directory,
            absolute_path: None,
            directory_identity: None,
            size: None,
            modified_at: None,
        };
        ui.tree.activate(true);
        let root = ui.tree.take_refresh().pop().unwrap();
        ui.tree.complete(root, Ok(vec![folder("src", "src")]), Ok);
        let parent = ui.tree.toggle("src").pop().unwrap();
        ui.tree
            .complete(parent, Ok(vec![folder("old", "src/old")]), Ok);
        let child = ui.tree.toggle("src/old").pop().unwrap();
        ui.tree.complete(child, Err("listing failed".into()), Ok);
        ui.panel = true;
        let mut rt = shell_runtime(ui);
        let retry = "file-retry-src/old";
        let has_retry = |rt: &Runtime<State>| accessible(&rt.accessibility_json(), retry).is_some();
        assert!(has_retry(&rt));
        click(&mut rt, "file-row-src");
        assert!(!has_retry(&rt));
        rt.update(|state, _| {
            let ui = state.files.as_mut().unwrap();
            assert!(ui.tree.errors().contains_key("src/old"));
            ui.retry_listing("/private", "src/old");
            assert!(!ui.tree.busy("src/old"));
            let parent = ui.tree.load("src", true).unwrap();
            ui.tree.complete(parent, Ok(vec![]), Ok);
        });
        click(&mut rt, "file-row-src");
        assert!(!has_retry(&rt));
        assert!(rt.state.files.as_ref().unwrap().tree.expanded("src"));
        http.quiet().await;
    });
}

#[test]
fn tab_selects_the_row_and_reaches_refresh_after_a_failed_listing() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let mut ui = http.ui(Store::default(), "files-tab");
        seed(&mut ui, 2);
        let failed = ui.tree.load(".", true).unwrap();
        ui.tree.complete(
            failed,
            Err(codenomad_client::files::ListingTooLarge.into()),
            Ok,
        );
        ui.panel = true;
        let mut rt = shell_runtime(ui);
        rt.poll = Some(crate::files::poll);
        let focused = |rt: &Runtime<State>, key: &str| {
            rt.elements()
                .iter()
                .any(|node| node.key.as_deref() == Some(key) && node.focused)
        };
        let tab = |rt: &mut Runtime<State>, shift| {
            let event = KeyEvent {
                key: Key::Tab,
                mods: Mods {
                    shift,
                    ..Mods::default()
                },
            };
            rt.key(event.clone());
            rt.frame(0.02);
            rt.key_up(event);
            rt.frame(0.02);
            rt.frame(0.02);
        };
        rt.update(|_, tx| tx.focus("right-panel-toggle", true));
        rt.frame(0.02);
        assert!(rt.state.files.as_ref().unwrap().tree.selected().is_none());
        for _ in 0..16 {
            tab(&mut rt, false);
            if focused(&rt, "file-row-file00.txt") {
                break;
            }
        }
        assert!(focused(&rt, "file-row-file00.txt"));
        assert_eq!(
            rt.state.files.as_ref().unwrap().tree.selected(),
            Some("file00.txt")
        );
        for next in [
            "workspace-actions:file00.txt:pinned:preview",
            "workspace-actions:file00.txt:inline:open-copy",
            "workspace-actions:file00.txt:inline:copy-path",
            "workspace-actions:file01.txt:pinned:preview",
            "workspace-actions:file01.txt:inline:open-copy",
            "workspace-actions:file01.txt:inline:copy-path",
            "file-retry-.",
        ] {
            tab(&mut rt, false);
            assert!(focused(&rt, next), "Tab should reach {next}");
        }
        assert_eq!(
            rt.state.files.as_ref().unwrap().tree.selected(),
            Some("file00.txt")
        );
        tab(&mut rt, true);
        assert!(focused(
            &rt,
            "workspace-actions:file01.txt:inline:copy-path"
        ));

        let a11y = rt.accessibility_json();
        assert!(
            a11y.to_string()
                .contains("private: more than 4,096 entries.")
        );
        let tree = accessible(&a11y, "workspace-tree").unwrap();
        assert_eq!(tree["role"], "tree");
        let row = accessible(tree, "file-row-file00.txt").unwrap();
        assert_eq!(row["role"], "tree-item");
        assert!(accessible(row, "workspace-actions:file00.txt:pinned:preview").is_some());
        assert!(accessible(tree, "file-retry-.").is_none());

        tab(&mut rt, false);
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.02);
        assert!(rt.state.files.as_ref().unwrap().tree.busy("."));
        http.request("GET", ".")
            .await
            .reply(503, serde_json::json!({"error": "still unavailable"}))
            .await;
    });
}

#[test]
fn enter_toggles_the_files_panel_and_the_preview_eye() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let mut ui = http.ui(Store::default(), "files-enter");
        seed(&mut ui, 2);
        let mut rt = shell_runtime(ui);
        let enter = |rt: &mut Runtime<State>, target: &str| {
            rt.update(|_, tx| tx.focus(target, true));
            rt.frame(0.02);
            assert!(
                rt.elements()
                    .iter()
                    .any(|e| e.focused && e.key.as_deref() == Some(target)),
                "{target} accepts focus"
            );
            let event = KeyEvent {
                key: Key::Enter,
                mods: Mods::default(),
            };
            rt.key(event.clone());
            rt.frame(0.02);
            rt.key_up(event);
            rt.update(|s, tx| {
                crate::shell::sync(s);
                crate::files::view::poll_actions(s, tx);
            });
            rt.frame(0.02);
        };
        assert!(rt.find("files-panel").is_none());
        enter(&mut rt, "right-panel-toggle");
        assert!(rt.find("files-panel").is_some());
        let pressed = |rt: &Runtime<State>| {
            rt.accessibility_tree()
                .nodes
                .into_iter()
                .find(|(_, node)| {
                    node.author_id() == Some("workspace-actions:file00.txt:pinned:preview")
                })
                .and_then(|(_, node)| node.toggled())
        };
        let off = pressed(&rt).expect("eye exposes its toggle state");
        let ticket = rt.state.notifications.navigation_ticket();
        enter(&mut rt, "workspace-actions:file00.txt:pinned:preview");
        assert_eq!(
            rt.state
                .files
                .as_ref()
                .unwrap()
                .reader
                .target()
                .unwrap()
                .path,
            "file00.txt"
        );
        assert_eq!(rt.state.notifications.navigation_ticket(), ticket + 1);
        assert_ne!(pressed(&rt), Some(off));
        enter(&mut rt, "workspace-actions:file00.txt:pinned:preview");
        assert!(rt.state.files.as_ref().unwrap().reader.target().is_none());
        assert_eq!(rt.state.notifications.navigation_ticket(), ticket + 2);
        assert_eq!(pressed(&rt), Some(off));
        http.quiet().await;
    });
}

#[test]
fn end_reveals_the_selected_row_and_exposes_every_row_selection_state() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let mut ui = http.ui(Store::default(), "files-reveal");
        seed(&mut ui, 40);
        ui.panel = true;
        let mut rt = shell_runtime(ui);
        rt.set_viewport((1000.0, 520.0), 1.0);
        rt.update(|_, tx| tx.focus("file-row-file00.txt", true));
        rt.frame(0.02);
        rt.key(KeyEvent {
            key: Key::End,
            mods: Mods::default(),
        });
        for _ in 0..45 {
            rt.frame(0.02);
        }
        assert!(
            rt.elements()
                .iter()
                .any(|node| node.key.as_deref() == Some("file-row-file39.txt")
                    && node.focused
                    && node.visible[3] > 0.0)
        );
        let mounted_rows: Vec<(String, Option<bool>)> = rt
            .accessibility_tree()
            .nodes
            .into_iter()
            .filter_map(|(_, node)| {
                let id = node.author_id()?;
                id.starts_with("file-row-")
                    .then(|| (id.to_owned(), node.is_selected()))
            })
            .collect();
        assert!(mounted_rows.len() >= 2);
        assert!(
            mounted_rows
                .iter()
                .any(|(id, state)| id == "file-row-file39.txt" && *state == Some(true))
        );
        assert!(mounted_rows.iter().all(|(id, state)| {
            if id == "file-row-file39.txt" {
                *state == Some(true)
            } else {
                *state == Some(false)
            }
        }));
        assert!(rt.state.files.as_ref().unwrap().reader.target().is_none());
        http.quiet().await;
    });
}

fn seed(ui: &mut crate::files::Ui, count: usize) {
    ui.tree.activate(true);
    let read = ui.tree.take_refresh().pop().unwrap();
    let rows = (0..count)
        .map(|i| {
            let name = format!("file{i:02}.txt");
            Entry {
                path: name.clone(),
                name,
                kind: EntryKind::File,
                absolute_path: None,
                directory_identity: None,
                size: None,
                modified_at: None,
            }
        })
        .collect();
    assert!(ui.tree.complete(read, Ok(rows), Ok));
}

#[test]
fn arrows_select_rows_and_space_on_the_separate_eye_opens_the_file() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let mut ui = http.ui(Store::default(), "tree-navigation");
        ui.panel = true;
        ui.tree.activate(true);
        let entries = ["notes.md", "image.png"].map(|name| Entry {
            name: name.into(),
            path: name.into(),
            kind: EntryKind::File,
            absolute_path: None,
            directory_identity: None,
            size: None,
            modified_at: None,
        });
        let read = ui.tree.take_refresh().pop().unwrap();
        assert!(ui.tree.complete(read, Ok(entries.to_vec()), Ok));
        let mut rt = shell_runtime(ui);
        let key = |rt: &mut Runtime<State>, key| {
            rt.key(KeyEvent {
                key,
                mods: Mods::default(),
            });
            rt.frame(0.02);
        };
        rt.update(|_, tx| tx.focus("file-row-notes.md", true));
        rt.frame(0.02);
        key(&mut rt, Key::Down);
        assert_eq!(
            rt.state.files.as_ref().unwrap().tree.selected(),
            Some("image.png")
        );
        key(&mut rt, Key::Enter);
        assert!(rt.state.files.as_ref().unwrap().reader.target().is_none());
        rt.update(|_, tx| tx.focus("workspace-actions:notes.md:pinned:preview", true));
        rt.frame(0.02);
        key(&mut rt, Key::Text(" ".into()));
        assert_eq!(
            rt.state
                .files
                .as_ref()
                .unwrap()
                .reader
                .target()
                .unwrap()
                .path,
            "notes.md"
        );
        assert_eq!(
            rt.state.files.as_ref().unwrap().tree.selected(),
            Some("image.png")
        );
        http.quiet().await;
    });
}

#[test]
fn listing_and_preview_errors_render_localized_alerts_without_raw_reqwest_text() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let mut ui = http.ui(Store::default(), "files-i18n-alerts");
        ui.panel = true;
        ui.tree.activate(true);
        let read = ui.tree.take_refresh().pop().unwrap();
        assert!(ui.tree.complete(
            read,
            Err("error sending request for url (http://127.0.0.1:9999/files): HTTP status code 502"
                .into()),
            Ok,
        ));
        ui.open("secret.rs".into());
        ui.reader
            .scene(Err(codenomad_client::files::FileError::AccessDenied.into()));
        let mut rt = shell_runtime_localized(ui);
        let (en_listing, en_preview) = crate::strings::with_locale("en", || {
            (
                crate::strings::t("directoryBrowser.load.errorFallback"),
                crate::strings::t("filesPanel.error.accessDenied"),
            )
        });
        for locale in ["en", "fr"] {
            crate::strings::with_locale(locale, || {
                rt.update(|_, _| {});
                rt.frame(0.02);
                let tree = rt.accessibility_json().to_string();
                let lower = tree.to_ascii_lowercase();
                for forbidden in [
                    "reqwest",
                    "error sending request",
                    "status code",
                    "127.0.0.1",
                    "file_access_denied",
                ] {
                    assert!(
                        !lower.contains(forbidden),
                        "raw detail `{forbidden}` leaked in locale {locale}: {tree}"
                    );
                }
                let expected_listing = crate::strings::t("directoryBrowser.load.errorFallback");
                let expected_preview = crate::strings::t("filesPanel.error.accessDenied");
                if locale == "fr" {
                    assert_ne!(expected_listing, en_listing);
                    assert_ne!(expected_preview, en_preview);
                    assert!(
                        !tree.contains(en_listing),
                        "stale English listing alert in locale {locale}: {tree}"
                    );
                    assert!(
                        !tree.contains(en_preview),
                        "stale English preview alert in locale {locale}: {tree}"
                    );
                }
                assert!(
                    tree.contains(expected_listing),
                    "listing fallback alert missing in locale {locale}: {tree}"
                );
                assert!(
                    tree.contains(expected_preview),
                    "preview access-denied alert missing in locale {locale}: {tree}"
                );
            });
        }
        http.quiet().await;
    });
}

#[test]
fn large_virtualized_tree_mounts_bounded_window_and_navigates_end_and_home() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let mut ui = http.ui(Store::default(), "files-virtual-large");
        seed(&mut ui, 400);
        ui.panel = true;
        let mut rt = shell_runtime(ui);
        rt.set_viewport((1000.0, 520.0), 1.0);
        rt.frame(0.02);

        let mounted_rows = |rt: &Runtime<State>| {
            rt.elements()
                .iter()
                .filter(|node| {
                    node.key
                        .as_deref()
                        .is_some_and(|key| key.starts_with("file-row-"))
                })
                .count()
        };
        let initial_mounted = mounted_rows(&rt);
        assert!(
            initial_mounted > 0 && initial_mounted < 120,
            "virtualized tree must mount only a bounded window of 400 rows, got {initial_mounted}"
        );

        rt.update(|_, tx| tx.focus("file-row-file00.txt", true));
        rt.frame(0.02);
        rt.key(KeyEvent {
            key: Key::End,
            mods: Mods::default(),
        });
        for _ in 0..60 {
            rt.frame(0.02);
        }
        assert!(
            rt.elements()
                .iter()
                .any(|node| node.key.as_deref() == Some("file-row-file399.txt")
                    && node.focused
                    && node.visible[3] > 0.0),
            "End must reveal and focus the last virtualized row"
        );
        assert_eq!(
            rt.state.files.as_ref().unwrap().tree.selected(),
            Some("file399.txt")
        );
        rt.update(|s, tx| {
            crate::files::view::poll_actions(s, tx);
        });
        rt.click("workspace-actions:file399.txt:pinned:preview");
        assert_eq!(
            rt.state
                .files
                .as_ref()
                .unwrap()
                .reader
                .target()
                .map(|target| target.path.as_str()),
            Some("file399.txt"),
            "clicking the last row's preview eye must open file399.txt"
        );
        rt.click("workspace-actions:file399.txt:pinned:preview");
        assert!(rt.state.files.as_ref().unwrap().reader.target().is_none());
        rt.update(|_, tx| tx.focus("file-row-file399.txt", true));
        rt.frame(0.02);

        rt.key(KeyEvent {
            key: Key::Home,
            mods: Mods::default(),
        });
        for _ in 0..60 {
            rt.frame(0.02);
        }
        assert!(
            rt.elements()
                .iter()
                .any(|node| node.key.as_deref() == Some("file-row-file00.txt")
                    && node.focused
                    && node.visible[3] > 0.0),
            "Home must reveal and focus the first virtualized row"
        );
        assert_eq!(
            rt.state.files.as_ref().unwrap().tree.selected(),
            Some("file00.txt")
        );
        http.quiet().await;
    });
}

#[test]
fn tab_reaches_visible_row_after_scrolling_large_virtualized_tree_past_tab_stop() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let mut ui = http.ui(Store::default(), "files-virtual-tab");
        seed(&mut ui, 400);
        ui.panel = true;
        let mut rt = shell_runtime(ui);
        // Keep a compact viewport tall enough for the workspace chrome, search bar, and first row
        // while staying far smaller than the 400-row virtualized tree.
        rt.set_viewport((1000.0, 520.0), 1.0);
        rt.frame(0.02);

        // Select the first row (previous manual tab_stop) then scroll far past it so it unmounts.
        rt.click("file-row-file00.txt");
        assert_eq!(
            rt.state.files.as_ref().unwrap().tree.selected(),
            Some("file00.txt")
        );
        rt.update(|_, tx| tx.scroll_to_instant("workspace-tree-scroll", 0.0, 2400.0));
        for _ in 0..10 {
            rt.frame(0.02);
        }
        assert!(
            rt.find("file-row-file00.txt").is_none(),
            "selected initial row must be unmounted after scrolling past it"
        );

        let tab = |rt: &mut Runtime<State>, shift| {
            let event = KeyEvent {
                key: Key::Tab,
                mods: Mods {
                    shift,
                    ..Mods::default()
                },
            };
            rt.key(event.clone());
            rt.frame(0.02);
            rt.key_up(event);
            rt.frame(0.02);
        };

        rt.update(|_, tx| tx.focus("right-panel-toggle", true));
        rt.frame(0.02);

        let mut focused_row = None;
        for _ in 0..16 {
            tab(&mut rt, false);
            if let Some(key) = rt.elements().iter().find_map(|node| {
                let key = node.key.as_deref()?;
                (node.focused && key.starts_with("file-row-") && node.visible[3] > 0.0)
                    .then(|| key.to_owned())
            }) {
                focused_row = Some(key);
                break;
            }
        }
        assert!(
            focused_row.is_some(),
            "Tab must focus a visible mounted file-row-* even after the selected row scrolls off-screen"
        );
        http.quiet().await;
    });
}

#[test]
fn nested_folders_expose_aria_level_and_sibling_positions_and_decode_tree_keys() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let mut ui = http.ui(Store::default(), "files-aria-nav");
        let entry = |name: &str, path: &str, kind: EntryKind| Entry {
            name: name.into(),
            path: path.into(),
            kind,
            absolute_path: None,
            directory_identity: None,
            size: None,
            modified_at: None,
        };
        ui.tree.activate(true);
        let root = ui.tree.take_refresh().pop().unwrap();
        ui.tree.complete(
            root,
            Ok(vec![
                entry("src", "src", EntryKind::Directory),
                entry("README.md", "README.md", EntryKind::File),
            ]),
            Ok,
        );
        let src_read = ui.tree.toggle("src").pop().unwrap();
        ui.tree.complete(
            src_read,
            Ok(vec![
                entry("a.rs", "src/a.rs", EntryKind::File),
                entry("b.rs", "src/b.rs", EntryKind::File),
            ]),
            Ok,
        );
        ui.panel = true;
        let mut rt = shell_runtime(ui);

        let a11y = rt.accessibility_json();
        let src = accessible(&a11y, "file-row-src").expect("src row");
        assert_eq!(src["role"], "tree-item");
        assert_eq!(src["level"], 1);
        assert_eq!(src["position"], 1);
        assert_eq!(src["setSize"], 2);
        assert!(
            src["states"]
                .as_array()
                .is_some_and(|states| states.iter().any(|s| s == "expanded"))
        );

        let a = accessible(&a11y, "file-row-src/a.rs").expect("a.rs row");
        assert_eq!(a["level"], 2);
        assert_eq!(a["position"], 1);
        assert_eq!(a["setSize"], 2);

        let b = accessible(&a11y, "file-row-src/b.rs").expect("b.rs row");
        assert_eq!(b["level"], 2);
        assert_eq!(b["position"], 2);
        assert_eq!(b["setSize"], 2);

        let readme = accessible(&a11y, "file-row-README.md").expect("README.md row");
        assert_eq!(readme["level"], 1);
        assert_eq!(readme["position"], 2);
        assert_eq!(readme["setSize"], 2);

        rt.update(|_, tx| tx.focus("file-row-src", true));
        rt.frame(0.02);

        // Modified arrows (Ctrl+Down) must not hijack tree navigation.
        rt.key(KeyEvent {
            key: Key::Down,
            mods: Mods {
                ctrl: true,
                ..Mods::default()
            },
        });
        rt.frame(0.02);
        assert_eq!(rt.state.files.as_ref().unwrap().tree.selected(), None);

        // Right on an expanded branch moves to its first visible child; Left returns to parent;
        // Left again collapses the expanded branch.
        let send = |rt: &mut Runtime<State>, key: Key| {
            rt.key(KeyEvent {
                key,
                mods: Mods::default(),
            });
            rt.frame(0.02);
        };
        send(&mut rt, Key::Right);
        assert_eq!(
            rt.state.files.as_ref().unwrap().tree.selected(),
            Some("src/a.rs")
        );
        send(&mut rt, Key::Left);
        assert_eq!(
            rt.state.files.as_ref().unwrap().tree.selected(),
            Some("src")
        );
        send(&mut rt, Key::Left);
        assert!(!rt.state.files.as_ref().unwrap().tree.expanded("src"));
        http.quiet().await;
    });
}
