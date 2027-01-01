use super::*;

#[test]
fn transcript_scope_resolution_excludes_unc_roots() {
    // The transcript resolves links against its session and worktree scope
    // directories, which are POSIX- or drive-rooted; a UNC-rooted scope
    // directory resolves nothing there, while the reader's scoped resolution
    // admits UNC shares.
    for (native, host) in [
        ("//server/share/repo", "//server/share/repo"),
        (r"\\server\share\repo", r"\\server\share\repo"),
    ] {
        assert_eq!(path_in_scope(native, host, "./src/a.md"), None, "{native}");
    }
    // A drive-mapped host scope still resolves through the service scope.
    assert_eq!(
        path_in_scope("/mnt/c/repo", "//server/share/repo", "README.md").as_deref(),
        Some("README.md")
    );
    // POSIX and drive scopes resolve as before.
    assert_eq!(
        path_in_scope("/work/linked", "/work/linked", "src/a.md").as_deref(),
        Some("src/a.md")
    );
    assert_eq!(
        path_in_scope("D:/repo", r"D:\repo", "src/a.md").as_deref(),
        Some("src/a.md")
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn clicking_non_ascii_file_links_opens_checkout_files_and_ignores_scripts() {
    use crate::files::test_http::Http;
    use rune::{Env, Runtime};
    use serde_json::json;
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut bound = http.backend.clone();
        bound.session_directory = Some("/linked/work".into());
        let mut s = crate::init();
        s.phase = crate::Phase::Ready;
        s.files = Some(http.ui(Default::default(), "test"));
        crate::git::connected_placed(&mut s, &bound, "linked");
        let row = crate::history::decode_message(&json!({
            "id":"links-nonascii", "type":"assistant", "text":"",
            "content":[{"type":"text", "text":"[Spec](docs/2026-11-26-算法工作台-café.md#L10-L20) · [FileUrl](file:///linked/work/docs/r%C3%A9sum%C3%A9%20%E7%AE%97%E6%B3%95.md#L1-L5) · [Js](javascript:alert(1)) · [Data](data:text/html,hi)"}],
            "time":{"completed":1}
        }))
        .unwrap();
        s.messages.push(row.into());
        let mut rt = Runtime::new(s, crate::view, (960.0, 820.0), Env::new(false, 1.0));
        rt.frame(0.0);

        let click_link = |rt: &mut Runtime<crate::State>, href: &str| {
            let [x, y, w, h] = rt
                .elements()
                .into_iter()
                .find(|node| node.role == "link" && node.key.as_deref() == Some(href))
                .unwrap_or_else(|| panic!("missing link {href:?}"))
                .rect;
            rt.pointer_down(x + w / 2.0, y + h / 2.0);
            rt.pointer_up(x + w / 2.0, y + h / 2.0);
            rt.frame(0.02);
        };

        for refused in ["javascript:alert(1)", "data:text/html,hi"] {
            click_link(&mut rt, refused);
            assert!(rt.take_url_requests().is_empty(), "{refused}");
            assert!(
                rt.state.files.as_ref().unwrap().reader.target().is_none(),
                "{refused}"
            );
        }

        click_link(&mut rt, "docs/2026-11-26-算法工作台-café.md#L10-L20");
        assert!(rt.take_url_requests().is_empty());
        let target = rt.state.files.as_ref().unwrap().reader.target().unwrap();
        assert_eq!(
            (&*target.directory, &*target.path),
            ("/linked/work", "docs/2026-11-26-算法工作台-café.md")
        );

        rt.state.files.as_mut().unwrap().reader.close();
        rt.frame(0.04);

        click_link(
            &mut rt,
            "file:///linked/work/docs/r%C3%A9sum%C3%A9%20%E7%AE%97%E6%B3%95.md#L1-L5",
        );
        assert!(rt.take_url_requests().is_empty());
        let target = rt.state.files.as_ref().unwrap().reader.target().unwrap();
        assert_eq!(
            (&*target.directory, &*target.path),
            ("/linked/work", "docs/résumé 算法.md")
        );
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn clicking_a_transcript_link_loads_the_conversation_checkout_not_the_browsed_tree() {
    use crate::files::test_http::{Http, wait};
    use rune::{Env, Runtime};
    use serde_json::json;
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut bound = http.backend.clone();
        bound.session_directory = Some("/linked/work".into());
        let mut s = crate::init();
        s.phase = crate::Phase::Ready;
        s.files = Some(http.ui(Default::default(), "test"));
        crate::git::connected_placed(&mut s, &bound, "linked");
        let row = crate::history::decode_message(&json!({
            "id":"link", "type":"assistant", "text":"",
            "content":[{"type":"text", "text":"[Project notes](docs/notes%20a.txt#top)"}],
            "time":{"completed":1}
        }))
        .unwrap();
        s.messages.push(row.into());
        let mut rt = Runtime::new(s, crate::view, (960.0, 820.0), Env::new(false, 1.0));
        rt.frame(0.0);
        let link = rt
            .elements()
            .into_iter()
            .find(|node| {
                node.role == "link" && node.key.as_deref() == Some("docs/notes%20a.txt#top")
            })
            .unwrap();
        let [x, y, w, h] = link.rect;
        rt.pointer_down(x + w / 2.0, y + h / 2.0);
        rt.pointer_up(x + w / 2.0, y + h / 2.0);
        rt.frame(0.02);
        assert!(rt.take_url_requests().is_empty());
        let target = rt.state.files.as_ref().unwrap().reader.target().unwrap();
        assert_eq!(
            (&*target.directory, &*target.path),
            ("/linked/work", "docs/notes a.txt")
        );
        rt.update(|s, tx| {
            crate::files::poll(s, 1.0, tx);
        });
        let request = http.accept().await;
        let first = request.header.lines().next().unwrap();
        assert!(first.starts_with("GET /api/workspaces/owned/files/preview?"));
        assert!(
            first.contains("directory=%2Flinked%2Fwork")
                && first.contains("path=docs%2Fnotes+a.txt"),
            "{first}"
        );
        request
            .preview("docs/notes a.txt", "TGlua2VkIGNoZWNrb3V0Cg==", None)
            .await;
        wait(async {
            loop {
                rt.update_if(|s, tx| crate::files::poll(s, 2.0, tx));
                if rt.state.files.as_ref().unwrap().reader.preview().is_some() {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await;
        assert_eq!(
            rt.state.files.as_ref().unwrap().tree.directory(),
            "/private"
        );
    });
}

#[test]
fn local_link_path_maps_wsl_service_paths_and_local_targets() {
    let wsl = Some(("/mnt/c/repo", "C:/repo"));
    assert_eq!(
        [
            "/mnt/c/repo/clip.mp4",
            "./clip.mp4",
            "file:C:/x/y.txt",
            "file:///mnt/c/repo/notes.md",
            "/mnt/c/repo",
            "./",
            "../outside.md",
        ]
        .map(|href| local_link_path(href, wsl)),
        [
            Some("C:/repo/clip.mp4".into()),
            Some("C:/repo/clip.mp4".into()),
            Some("C:/x/y.txt".into()),
            Some("C:/repo/notes.md".into()),
            Some("C:/repo".into()),
            Some("C:/repo/.".into()),
            Some("C:/repo/../outside.md".into()),
        ]
    );
    assert_eq!(
        path_in_scope("/mnt/c/repo", "C:/repo", "C:/repo/README.md").as_deref(),
        Some("README.md")
    );
    assert_eq!(
        path_in_scope("/mnt/c/repo", "C:/repo", "/mnt/c/repo/README.md").as_deref(),
        Some("README.md")
    );
    for ignored in [
        "https://example.org/x",
        "mailto:team@example.org",
        "javascript:alert(1)",
        "//server/share/a",
        r"\\server\share\a",
        "#section",
    ] {
        assert_eq!(local_link_path(ignored, wsl), None, "{ignored}");
    }
    assert_eq!(
        display_path("C:/Users/me/bato.jpg"),
        r"C:\Users\me\bato.jpg"
    );
    assert_eq!(display_path("/fixture-root/docs"), "/fixture-root/docs");

    crate::strings::with_locale("en", || {
        let scope = Some(("/fixture-root", "/fixture-root"));
        assert_eq!(
            help_for_scope("file:///C:/Users/me/bato.jpg", true, scope, true).as_deref(),
            Some("C:\\Users\\me\\bato.jpg\nOpens with your system.")
        );
        assert_eq!(
            help_for_scope("./docs", true, scope, false).as_deref(),
            Some(
                "/fixture-root/docs\nOpens in the file preview when it can show it, otherwise with your system. Ctrl+click (⌘-click on macOS) or middle-click opens it with your system."
            )
        );
        assert_eq!(
            help_for_scope("./README.md", false, scope, false).as_deref(),
            Some("Opens in the file preview.")
        );
        assert_eq!(
            help_for_scope("../outside.md", false, scope, false).as_deref(),
            Some("/fixture-root/../outside.md\nOpens in the file preview.")
        );
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn desktop_local_links_route_plain_and_modified_clicks_with_fallback_and_notices() {
    use crate::{
        files::test_http::Http,
        platform::workspace_open::{LocalPathKeep, LocalPathResult},
        shell::workspace_open::{release_held_local_open_for_test, set_local_open_hook_for_test},
    };
    use rune::{Env, Mods, PhysicalInput, Runtime};
    use serde_json::json;
    use std::{cell::RefCell, rc::Rc};

    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut bound = http.backend.clone();
        bound.session_directory = Some("/fixture-root".into());
        let mut s = crate::init();
        s.phase = crate::Phase::Ready;
        s.files = Some(http.ui(Default::default(), "test").with_local(true));
        crate::git::connected_placed(&mut s, &bound, "root");
        crate::settings::notification_fixture(&s);
        crate::settings::notification_test_config(
            &s,
            json!({"settings":{"notificationRouting":{
                "files":{"screen":true,"history":true,"system":false}
            }}}),
        );
        s.notifications.record();

        let opened = Rc::new(RefCell::new(Vec::<(String, LocalPathKeep)>::new()));
        let hold_readme = Rc::new(RefCell::new(false));
        {
            let opened = opened.clone();
            let hold_readme = hold_readme.clone();
            set_local_open_hook_for_test(&mut s, move |path, keep| {
                opened.borrow_mut().push((path.to_owned(), keep));
                if path.ends_with("/README.md") && keep == LocalPathKeep::Text {
                    if *hold_readme.borrow() {
                        return None;
                    }
                    return Some(Ok(LocalPathResult::Kept));
                }
                if (path.ends_with("/shot.png") || path.ends_with("/clip.mp4"))
                    && keep == LocalPathKeep::Files
                {
                    return Some(Ok(LocalPathResult::Kept));
                }
                if path.ends_with("/gone.md") {
                    return Some(Ok(LocalPathResult::Missing));
                }
                if path.ends_with("/locked") {
                    return Some(Err("Access denied".into()));
                }
                Some(Ok(LocalPathResult::Opened))
            });
        }

        let markdown = concat!(
            "[Docs](./docs) · [Clip](./media/clip.mp4) · [Readme](./README.md) · ",
            "[Shot](./shot.png) · [Album](./album.png) · ",
            "[FileIn](file:///fixture-root/notes.md) · ",
            "[FileOut](file:///C:/Users/me/bato.jpg) · ",
            "[Outside](../outside.md) · [Gone](./gone.md) · [Locked](./locked)"
        );
        let row = crate::history::decode_message(&json!({
            "id": "desktop-links",
            "type": "assistant",
            "text": "",
            "content": [{"type": "text", "text": markdown}],
            "time": {"completed": 1}
        }))
        .unwrap();
        s.messages.push(row.into());

        let mut rt = Runtime::new(
            s,
            |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
            (1100.0, 820.0),
            Env::new(false, 1.0),
        );
        rt.frame(0.0);

        let link_center = |rt: &mut Runtime<crate::State>, href: &str| {
            let [x, y, w, h] = rt
                .elements()
                .into_iter()
                .find(|node| node.role == "link" && node.key.as_deref() == Some(href))
                .unwrap_or_else(|| panic!("missing link {href:?}"))
                .rect;
            (x + w / 2.0, y + h / 2.0)
        };
        let poll_open = |rt: &mut Runtime<crate::State>| {
            rt.update(|s, tx| {
                crate::strings::with_locale("en", || {
                    let _ = crate::shell::workspace_open::poll(s);
                    let _ = crate::shell::notifications::poll(s, tx);
                    let _ = crate::shell::notifications::poll_app_notices(s, 1.0, tx);
                });
            });
            rt.frame(0.02);
        };
        let plain_click = |rt: &mut Runtime<crate::State>, href: &str| {
            crate::strings::with_locale("en", || {
                let (x, y) = link_center(rt, href);
                rt.pointer_down(x, y);
                rt.pointer_up(x, y);
                rt.frame(0.02);
                poll_open(rt);
            });
        };

        // A folder opens with the system. A video uses the same scoped reader as an image.
        plain_click(&mut rt, "./docs");
        assert!(rt.state.files.as_ref().unwrap().reader.target().is_none());
        plain_click(&mut rt, "./media/clip.mp4");
        assert_eq!(
            rt.state
                .files
                .as_ref()
                .unwrap()
                .reader
                .target()
                .unwrap()
                .path,
            "media/clip.mp4"
        );
        rt.state.files.as_mut().unwrap().reader.close();
        rt.frame(0.04);

        // Worktree text and image files fall back to the file reader; image-named folders open with the system.
        plain_click(&mut rt, "./README.md");
        assert_eq!(
            rt.state
                .files
                .as_ref()
                .unwrap()
                .reader
                .target()
                .map(|t| t.path.as_str()),
            Some("README.md")
        );
        rt.state.files.as_mut().unwrap().reader.close();
        rt.frame(0.04);

        plain_click(&mut rt, "./shot.png");
        assert_eq!(
            rt.state
                .files
                .as_ref()
                .unwrap()
                .reader
                .target()
                .map(|t| t.path.as_str()),
            Some("shot.png")
        );
        rt.state.files.as_mut().unwrap().reader.close();
        rt.frame(0.04);

        plain_click(&mut rt, "./album.png");
        assert!(rt.state.files.as_ref().unwrap().reader.target().is_none());

        // A plain file link gets a reader fallback even outside the worktree.
        plain_click(&mut rt, "file:///fixture-root/notes.md");
        plain_click(&mut rt, "file:///C:/Users/me/bato.jpg");
        plain_click(&mut rt, "../outside.md");
        {
            let (x, y) = link_center(&mut rt, "./README.md");
            rt.physical_input(PhysicalInput::Modifiers(Mods {
                ctrl: true,
                ..Mods::default()
            }));
            rt.frame(0.0);
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.02);
            rt.physical_input(PhysicalInput::Modifiers(Mods::default()));
            rt.frame(0.0);
            poll_open(&mut rt);
        }
        {
            let (x, y) = link_center(&mut rt, "./docs");
            rune_theme_codenomad::markdown::middle_click(&mut rt, x, y);
            rt.frame(0.02);
            poll_open(&mut rt);
        }
        assert!(rt.state.files.as_ref().unwrap().reader.target().is_none());

        assert_eq!(
            opened.borrow().as_slice(),
            &[
                ("/fixture-root/docs".into(), LocalPathKeep::Text),
                ("/fixture-root/media/clip.mp4".into(), LocalPathKeep::Files),
                ("/fixture-root/README.md".into(), LocalPathKeep::Text),
                ("/fixture-root/shot.png".into(), LocalPathKeep::Files),
                ("/fixture-root/album.png".into(), LocalPathKeep::Files),
                ("/fixture-root/notes.md".into(), LocalPathKeep::Text),
                ("C:/Users/me/bato.jpg".into(), LocalPathKeep::Files),
                ("/fixture-root/../outside.md".into(), LocalPathKeep::Text),
                ("/fixture-root/README.md".into(), LocalPathKeep::None),
                ("/fixture-root/docs".into(), LocalPathKeep::None),
            ]
        );

        // The preference changes an existing message. Menu choices keep their meaning.
        crate::settings::fixture_transcript(&mut rt.state, json!({"openLinksExternally": true}));
        // Outside the double-click interval of the Ctrl+click on this same word.
        rt.frame(1.0);
        opened.borrow_mut().clear();
        plain_click(&mut rt, "./README.md");
        assert_eq!(
            opened.take(),
            [("/fixture-root/README.md".into(), LocalPathKeep::None)]
        );
        let (x, y) = link_center(&mut rt, "./README.md");
        rune_theme_codenomad::markdown::middle_click(&mut rt, x, y);
        rt.frame(0.02);
        poll_open(&mut rt);
        assert_eq!(
            opened.take(),
            [("/fixture-root/README.md".into(), LocalPathKeep::Text)]
        );
        for (choice, expected) in [
            ("open", LocalPathKeep::None),
            ("preview", LocalPathKeep::Text),
        ] {
            rt.state.files.as_mut().unwrap().reader.close();
            rt.frame(0.04);
            let (x, y) = link_center(&mut rt, "./README.md");
            rt.secondary_down(x, y);
            rt.secondary_up(x, y);
            rt.frame(0.02);
            rt.resolve_popup(Some(choice)).unwrap();
            poll_open(&mut rt);
            assert_eq!(
                opened.take(),
                [("/fixture-root/README.md".into(), expected)]
            );
        }
        crate::settings::notification_test_config(
            &rt.state,
            json!({"settings":{"notificationRouting":{
                "files":{"screen":true,"history":true,"system":false}
            }}}),
        );
        rt.state.files.as_mut().unwrap().reader.close();
        rt.frame(0.04);

        // Missing files and opener failures emit error notices.
        plain_click(&mut rt, "./gone.md");
        plain_click(&mut rt, "./locked");
        let a11y = rt.accessibility_json().to_string();
        assert!(a11y.contains("Not found: /fixture-root/gone.md"), "{a11y}");
        assert!(a11y.contains("Access denied"), "{a11y}");

        // A late fallback never replaces a file opened meanwhile.
        *hold_readme.borrow_mut() = true;
        {
            let (x, y) = link_center(&mut rt, "./README.md");
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.02);
        }
        rt.update(|s, _| {
            assert!(crate::files::open_session_path(
                s,
                &bound,
                "/fixture-root".into(),
                "other.md".into()
            ));
            release_held_local_open_for_test(s, Ok(LocalPathResult::Kept));
        });
        poll_open(&mut rt);
        assert_eq!(
            rt.state
                .files
                .as_ref()
                .unwrap()
                .reader
                .target()
                .map(|t| t.path.as_str()),
            Some("other.md")
        );
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_remote_tab_reads_a_file_outside_the_project_from_its_server() {
    use crate::{
        files::test_http::{Http, wait},
        platform::workspace_open::LocalPathResult,
        shell::workspace_open::set_local_open_hook_for_test,
    };
    use std::{cell::Cell, rc::Rc};

    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut bound = http.backend.clone();
        bound.session_directory = Some("/remote/repo".into());
        let mut s = crate::init();
        s.files = Some(http.ui(Default::default(), "test").with_local(false));
        crate::git::connected_placed(&mut s, &bound, "root");

        let called = Rc::new(Cell::new(false));
        let called_hook = called.clone();
        set_local_open_hook_for_test(&mut s, move |_, _| {
            called_hook.set(true);
            Some(Ok(LocalPathResult::Opened))
        });

        assert!(!can_open_local_paths(&s));
        assert!(open(&mut s, "file:///var/log/app.log", false));
        assert!(!called.get());
        s.files.as_mut().unwrap().poll(0.0);
        let request = http.accept().await;
        assert!(
            request.header.starts_with(
                "GET /api/filesystem/files/content?path=%2Fvar%2Flog%2Fapp.log&encoding=base64 "
            ),
            "{}",
            request.header
        );
        request
            .reply(
                200,
                serde_json::json!({"path":"/var/log/app.log", "encoding":"base64",
                    "contents":"cmVhZHk=", "version":"v1"}),
            )
            .await;
        wait(async {
            loop {
                let ui = s.files.as_mut().unwrap();
                ui.poll(0.1);
                if ui.reader.preview().is_some() {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        })
        .await;
        let ui = s.files.as_ref().unwrap();
        assert_eq!(ui.reader.preview().unwrap().bytes, b"ready");
        assert_eq!(ui.document.edit().text, "ready");
        // The server writes project files only.
        assert!(!ui.document.editable());
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn loopback_forwarded_remote_launcher_cannot_open_local_paths() {
    use crate::{
        files::test_http::Http, platform::workspace_open::LocalPathResult,
        shell::workspace_open::set_local_open_hook_for_test,
    };
    use std::{cell::Cell, rc::Rc};

    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut bound = http.backend.clone();
        bound.session_directory = Some("/fixture-root".into());
        let mut s = crate::init();
        // Loopback URL makes files.local true even when the launcher is not a local connection.
        s.files = Some(http.ui(Default::default(), "test").with_local(true));
        crate::git::connected_placed(&mut s, &bound, "root");
        let launcher = crate::launcher::Launcher::fixture();
        assert!(!launcher.local_connection());
        s.screen = crate::Screen::Chat {
            launcher: Some(Box::new(launcher)),
        };

        let called = Rc::new(Cell::new(false));
        let called_hook = called.clone();
        set_local_open_hook_for_test(&mut s, move |_, _| {
            called_hook.set(true);
            Some(Ok(LocalPathResult::Opened))
        });

        assert!(files::is_local(&s));
        assert!(!can_open_local_paths(&s));
        // A plain click on a worktree path opens in the in-app reader.
        assert!(open(&mut s, "./README.md", false));
        assert!(!called.get());
        assert_eq!(
            s.files
                .as_ref()
                .unwrap()
                .reader
                .target()
                .map(|t| t.path.as_str()),
            Some("README.md")
        );
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn whitespace_padded_file_urls_open_with_system_and_trim_paths() {
    use crate::{
        files::test_http::Http, platform::workspace_open::LocalPathResult,
        shell::workspace_open::set_local_open_hook_for_test,
    };
    use std::{cell::RefCell, rc::Rc};

    let scope = Some(("/fixture-root", "/fixture-root"));
    assert_eq!(
        local_link_path("  file:///fixture-root/notes.md  ", scope).as_deref(),
        Some("/fixture-root/notes.md")
    );
    assert_eq!(
        local_link_path(" file:///C:/Users/me/bato.jpg\t", scope).as_deref(),
        Some("C:/Users/me/bato.jpg")
    );
    let oversized = format!("file:///fixture-root/{}", "a".repeat(32768));
    assert_eq!(local_file_url_path(&oversized), None);
    let inside_help =
        help_for_scope(" file:///fixture-root/notes.md ", true, scope, true).expect("inside help");
    assert!(
        inside_help.ends_with(crate::strings::t("markdown.link.systemOpens")),
        "{inside_help}"
    );
    let outside_help =
        help_for_scope(" file:///C:/Users/me/bato.jpg ", true, scope, true).expect("outside help");
    assert_eq!(
        outside_help,
        format!(
            "C:\\Users\\me\\bato.jpg\n{}",
            crate::strings::t("markdown.link.systemOpens")
        )
    );

    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut bound = http.backend.clone();
        bound.session_directory = Some("/fixture-root".into());
        let mut s = crate::init();
        s.files = Some(http.ui(Default::default(), "test").with_local(true));
        crate::git::connected_placed(&mut s, &bound, "root");

        let opened: Rc<RefCell<Vec<(String, LocalPathKeep)>>> = Rc::new(RefCell::new(Vec::new()));
        let opened_hook = opened.clone();
        set_local_open_hook_for_test(&mut s, move |path, keep| {
            opened_hook.borrow_mut().push((path.to_owned(), keep));
            Some(Ok(LocalPathResult::Opened))
        });

        assert!(open(&mut s, " file:///fixture-root/notes.md ", true));
        assert!(open(&mut s, "\tfile:///C:/Users/me/bato.jpg  ", true));
        assert_eq!(
            opened.borrow().as_slice(),
            &[
                ("/fixture-root/notes.md".into(), LocalPathKeep::None),
                ("C:/Users/me/bato.jpg".into(), LocalPathKeep::None),
            ]
        );
        assert!(s.files.as_ref().unwrap().reader.target().is_none());
    });
}

#[test]
fn colon_and_hash_line_anchors_resolve_to_clean_file_paths_and_tooltips() {
    let scope = Some(("/fixture-root", "/fixture-root"));
    for (href, want_rel, want_local) in [
        ("src/app.ts:123", "src/app.ts", "/fixture-root/src/app.ts"),
        ("src/app.ts:10:5", "src/app.ts", "/fixture-root/src/app.ts"),
        ("README.md:42", "README.md", "/fixture-root/README.md"),
        (
            "docs/算法.md#L10-L20",
            "docs/算法.md",
            "/fixture-root/docs/算法.md",
        ),
        (
            "docs/算法.md:8:2",
            "docs/算法.md",
            "/fixture-root/docs/算法.md",
        ),
    ] {
        assert_eq!(
            resolve(href, "/fixture-root").as_deref(),
            Some(want_rel),
            "{href}"
        );
        assert_eq!(
            local_link_path(href, scope).as_deref(),
            Some(want_local),
            "{href}"
        );
    }
    assert_eq!(
        resolve(r"C:\work\linked\src\app.ts:10:5", r"C:\work\linked").as_deref(),
        Some("src/app.ts")
    );
    assert_eq!(resolve("javascript:1", "/fixture-root"), None);
    assert_eq!(resolve("http:80", "/fixture-root"), None);
    assert_eq!(
        resolve(&literal("logs/run:12"), "/fixture-root").as_deref(),
        Some("logs/run:12")
    );
    assert_eq!(
        resolve(&literal("/fixture-root/logs/run:12"), "/fixture-root").as_deref(),
        Some("logs/run:12")
    );
    assert_eq!(
        resolve(&literal(r"C:\work\linked\src\app.ts"), r"C:\work\linked").as_deref(),
        Some("src/app.ts")
    );
    crate::strings::with_locale("en", || {
        let help = help_for_scope("src/app.ts:10:5", true, scope, false).expect("desktop tooltip");
        assert!(help.starts_with("/fixture-root/src/app.ts\n"), "{help}");
        assert!(help.ends_with(crate::strings::t("markdown.link.pathOpens")));
    });
}
