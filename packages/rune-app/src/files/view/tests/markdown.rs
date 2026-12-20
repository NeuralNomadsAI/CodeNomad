use super::super::markdown::document_link;
use super::*;

const REMOTE: &str = "https://example.invalid/never";

async fn markup(rt: &mut Runtime<State>, http: &http::Http) {
    let cases: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../tests/fixtures/reader-content.json"
    ))
    .unwrap();
    let case = cases["documents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["name"] == "markup.md")
        .unwrap();
    open(rt, http, "markup.md", case["base64"].as_str().unwrap()).await;
}
fn markdown_text(rt: &mut Runtime<State>, text: String) {
    rt.update(|state, _| {
        let ui = state.files.as_mut().unwrap();
        let scope = ui.document.scope();
        ui.document.input(scope).replace_text(&text);
        ui.document.changed(scope);
    });
    rt.frame(0.02);
}

#[cfg(feature = "test-support")]
#[test]
fn remote_markdown_image_decodes_in_the_reader_without_backend_credentials() {
    use base64::Engine;
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let seed = http
            .backend
            .client
            .get(format!("{}seed", http.backend.base));
        let seeded = tokio::spawn(async move { seed.send().await });
        let request = http.accept().await;
        assert!(request.header.starts_with("GET /seed "));
        request.send("HTTP/1.1 204 No Content\r\nSet-Cookie: codenomad=fixture; Path=/\r\nConnection: close\r\n\r\n", &[]).await;
        assert_eq!(seeded.await.unwrap().unwrap().status(), 204);
        let mut rt = runtime(http.ui(Store::default(), "markdown-remote-image"));
        let encode = base64::engine::general_purpose::STANDARD;
        let text = format!(
            "![picture]({}picture.png)\n\n![local](./private.png)",
            http.backend.base
        );
        open(&mut rt, &http, "image.md", &encode.encode(text)).await;
        let request = http.accept().await;
        assert!(request.header.starts_with("GET /picture.png "));
        let headers = request.header.to_ascii_lowercase();
        for forbidden in ["cookie:", "authorization:", "referer:"] {
            assert!(!headers.contains(forbidden), "{headers}");
        }
        let cases: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../tests/fixtures/reader-content.json"
        ))
        .unwrap();
        let image = encode
            .decode(cases["images"][0]["base64"].as_str().unwrap())
            .unwrap();
        let header = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            image.len()
        );
        request.send(&header, &image).await;
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            rt.update_if(|state, _| state.files.as_mut().unwrap().poll(20.0));
            rt.frame(0.02);
            let pictures = &rt.state.files.as_ref().unwrap().pictures.shown;
            if pictures
                .values()
                .any(|image| image.is_ready() && image.error().is_none())
                && rt
                    .elements()
                    .iter()
                    .any(|node| node.role == "image" && node.label.as_deref() == Some("picture"))
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "Markdown image did not decode and mount"
            );
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        http.quiet().await;
    });
}

#[test]
fn rendered_scroll_survives_switching_to_source_and_back() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let mut rt = runtime(http.ui(Store::default(), "markdown-position"));
        markup(&mut rt, &http).await;
        markdown_text(
            &mut rt,
            format!("# Reader\n\n{}", "Long document paragraph.\n\n".repeat(180)),
        );
        rt.update(|_, tx| tx.scroll_to_y("file-rendered-scroll", 350.0));
        for _ in 0..30 {
            rt.frame(0.02);
        }
        let offset = |rt: &Runtime<State>| {
            rt.state
                .files
                .as_ref()
                .unwrap()
                .presentation
                .rendered_scroll
                .offset()
        };
        let before = offset(&rt);
        assert_eq!(before, 350.0);
        click(&mut rt, "file-source-toggle");
        assert!(rt.elements().iter().any(|node| {
            node.key
                .as_deref()
                .is_some_and(|key| key.starts_with("file-source-scroll"))
        }));
        let scope = rt.state.files.as_ref().unwrap().document.scope();
        let viewport = rt.state.files.as_ref().unwrap().document.source_viewport();
        let (x, y) = rt.find("file-source-toggle").unwrap();
        for _ in 0..2 {
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
        }
        rt.frame(0.02);
        assert!(rt.state.files.as_ref().unwrap().presentation.source);
        rt.update(|_, tx| tx.scroll_to_instant(format!("file-source-scroll-{scope}"), 0.0, 100.0));
        rt.frame(0.02);
        assert_eq!(viewport.captured_scroll()[1], 100.0);
        click(&mut rt, "file-source-toggle");
        for _ in 0..30 {
            rt.frame(0.02);
        }
        assert_eq!(offset(&rt), before);
        http.quiet().await;
    });
}

#[test]
fn rendered_code_wrap_and_copy_are_per_block() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let mut rt = runtime(http.ui(Store::default(), "markdown-code"));
        let clipboard = rune::clipboard::memory();
        rt.use_clipboard(&clipboard);
        markup(&mut rt, &http).await;
        markdown_text(
            &mut rt,
            "```ts\nconst a = 1;\n```\n\n```ts\nconst b = 2;\n```".into(),
        );
        assert!(
            rt.state
                .files
                .as_ref()
                .unwrap()
                .presentation
                .unwrapped_blocks
                .is_empty()
        );
        click(&mut rt, "file-code-wrap-0");
        assert_eq!(
            rt.state
                .files
                .as_ref()
                .unwrap()
                .presentation
                .unwrapped_blocks
                .iter()
                .copied()
                .collect::<Vec<_>>(),
            [(0, 0)]
        );
        rt.update(|_, tx| tx.focus("file-code-copy-1", true));
        rt.frame(0.02);
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.02);
        assert_eq!(
            clipboard.text().as_ref().map(|text| text.trim_end()),
            Some("const b = 2;")
        );
        http.quiet().await;
    });
}

#[test]
fn enter_activates_the_focused_view_toggle_and_refresh() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let mut rt = runtime(http.ui(Store::default(), "reader-toolbar"));
        markup(&mut rt, &http).await;
        let activate = |rt: &mut Runtime<State>, key: &'static str| {
            rt.update(|_, tx| tx.focus(key, true));
            rt.frame(0.02);
            rt.key(KeyEvent {
                key: Key::Enter,
                mods: Mods::default(),
            });
            rt.frame(0.02);
        };
        activate(&mut rt, "file-source-toggle");
        assert!(
            rt.elements()
                .iter()
                .any(|node| editable_source(&node.path, &node.role))
        );
        activate(&mut rt, "file-refresh");
        rt.update_if(|state, _| state.files.as_mut().unwrap().poll(20.0));
        http.request("GET", "markup.md")
            .await
            .preview("markup.md", "c2Vjb25k", Some("v2"))
            .await;
        settle(&mut rt).await;
        assert_eq!(
            rt.state.files.as_ref().unwrap().document.edit().text,
            "second"
        );
        http.quiet().await;
    });
}

#[test]
fn rendered_document_without_links_has_a_keyboard_scroll_stop() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let mut rt = runtime(http.ui(Store::default(), "markdown-scroll"));
        markup(&mut rt, &http).await;
        rt.update(|state, _| {
            let ui = state.files.as_mut().unwrap();
            let scope = ui.document.scope();
            ui.document.input(scope).text = format!(
                "# Read me\n\n{}",
                "More text in the document.\n\n".repeat(120)
            );
            ui.document.changed(scope);
        });
        rt.frame(0.02);
        let focused = |rt: &Runtime<State>| {
            rt.elements()
                .iter()
                .any(|node| node.key.as_deref() == Some("file-rendered-scroll") && node.focused)
        };
        for _ in 0..20 {
            if focused(&rt) {
                break;
            }
            rt.key(KeyEvent {
                key: Key::Tab,
                mods: Mods::default(),
            });
            rt.frame(0.02);
        }
        assert!(focused(&rt));
        let y = |rt: &Runtime<State>| {
            rt.elements()
                .into_iter()
                .find(|node| node.text.as_deref() == Some("Read me"))
                .unwrap()
                .rect[1]
        };
        let before = y(&rt);
        rt.key(KeyEvent {
            key: Key::Text(" ".into()),
            mods: Mods::default(),
        });
        rt.frame(0.02);
        assert!(y(&rt) < before);
        rt.key(KeyEvent {
            key: Key::Text(" ".into()),
            mods: Mods {
                shift: true,
                ..Mods::default()
            },
        });
        rt.frame(0.02);
        assert_eq!(y(&rt), before);
        http.quiet().await;
    });
}

#[test]
fn space_follows_the_reader_scroll_instead_of_activating_a_focused_link() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let mut rt = runtime(http.ui(Store::default(), "markdown-space"));
        markup(&mut rt, &http).await;
        rt.update(|state, _| {
            let ui = state.files.as_mut().unwrap();
            let scope = ui.document.scope();
            ui.document
                .input(scope)
                .text
                .push_str(&"\n\nMore text in the document.".repeat(120));
            ui.document.changed(scope);
        });
        rt.frame(0.02);
        for _ in 0..20 {
            if rt
                .elements()
                .iter()
                .any(|node| node.key.as_deref() == Some(REMOTE) && node.focused)
            {
                break;
            }
            rt.key(KeyEvent {
                key: Key::Tab,
                mods: Mods::default(),
            });
            rt.frame(0.02);
        }
        assert!(
            rt.elements()
                .iter()
                .any(|node| node.key.as_deref() == Some(REMOTE) && node.focused)
        );
        let paragraph_y = |rt: &Runtime<State>| {
            rt.elements()
                .into_iter()
                .find(|node| node.text.as_deref() == Some("safe remote"))
                .unwrap()
                .rect[1]
        };
        let before = paragraph_y(&rt);
        rt.key(KeyEvent {
            key: Key::Text(" ".into()),
            mods: Mods::default(),
        });
        rt.frame(0.02);
        assert!(paragraph_y(&rt) < before);
        assert!(rt.take_url_requests().is_empty());
        http.quiet().await;
    });
}

fn roles(node: &rune::rune_json::Value, role: &str, name: &str) -> bool {
    (node["role"] == role && node["name"] == name)
        || node["children"]
            .as_array()
            .is_some_and(|children| children.iter().any(|child| roles(child, role, name)))
}

#[test]
fn links_expose_semantics_and_open_by_pointer_and_keyboard_while_text_stays_copyable() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let mut rt = runtime(http.ui(Store::default(), "markdown-gestures"));
        let clipboard = rune::clipboard::memory();
        rt.use_clipboard(&clipboard);
        markup(&mut rt, &http).await;
        let tree = rt.accessibility_json();
        assert!(roles(&tree, "link", "remote"), "{tree:#}");
        assert!(roles(&tree, "image", "blocked"), "{tree:#}");
        assert!(rt.take_url_requests().is_empty());

        click(&mut rt, REMOTE);
        assert_eq!(rt.take_url_requests(), [REMOTE]);
        for _ in 0..20 {
            if rt
                .elements()
                .iter()
                .any(|node| node.key.as_deref() == Some(REMOTE) && node.focused)
            {
                break;
            }
            rt.key(KeyEvent {
                key: Key::Tab,
                mods: Mods::default(),
            });
            rt.frame(0.02);
        }
        assert!(
            rt.elements()
                .iter()
                .any(|node| { node.key.as_deref() == Some(REMOTE) && node.focused })
        );
        for (key, opened) in [(Key::Enter, true), (Key::Text(" ".into()), false)] {
            rt.key(KeyEvent {
                key,
                mods: Mods::default(),
            });
            rt.frame(0.02);
            assert_eq!(
                rt.take_url_requests(),
                if opened { vec![REMOTE] } else { vec![] }
            );
        }

        let paragraph = rt
            .elements()
            .into_iter()
            .find(|node| node.text.as_deref() == Some("safe remote"))
            .unwrap();
        let [x, y, w, h] = paragraph.rect;
        rt.pointer_down(x + 1.0, y + h / 2.0);
        rt.pointer_move(x + w - 1.0, y + h / 2.0);
        rt.pointer_up(x + w - 1.0, y + h / 2.0);
        rt.frame(0.02);
        assert_eq!(rt.selected_text().as_deref(), Some("safe remote"));
        rt.key(KeyEvent {
            key: Key::Command('c'),
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        });
        rt.frame(0.02);
        assert_eq!(
            clipboard.text().map(|text| text.to_string()).as_deref(),
            Some("safe remote")
        );
        assert!(
            rt.take_url_requests().is_empty(),
            "selection must not activate a link"
        );
        http.quiet().await;
    });
}

#[test]
fn markdown_url_gestures_keep_the_platform_scheme_gate() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let mut rt = runtime(http.ui(Store::default(), "markdown-schemes"));
        markup(&mut rt, &http).await;
        let urls = [
            ("https://example.invalid/one", true),
            ("mailto:test@example.invalid", true),
            ("javascript:alert%281%29", false),
            ("file:///C:/private.txt", false),
            ("myapp://exec", false),
            ("data:text/html,payload", false),
            ("#reader", false),
        ];
        let markdown = urls
            .iter()
            .chain(std::iter::once(&("./notes.md", false)))
            .enumerate()
            .map(|(i, (url, _))| format!("[destination{i}]({url})"))
            .collect::<Vec<_>>()
            .join("\n\n");
        rt.update(|state, _| {
            let ui = state.files.as_mut().unwrap();
            let scope = ui.document.scope();
            ui.document.input(scope).text = markdown;
            ui.document.changed(scope);
        });
        for _ in 0..30 {
            rt.frame(0.02);
        }
        for (url, allowed) in urls {
            click(&mut rt, url);
            assert_eq!(
                rt.take_url_requests(),
                if allowed {
                    vec![url.to_owned()]
                } else {
                    vec![]
                },
                "{url}"
            );
            assert_eq!(
                rt.state
                    .files
                    .as_ref()
                    .unwrap()
                    .reader
                    .target()
                    .unwrap()
                    .path,
                "markup.md",
                "{url}"
            );
        }
        // External gestures never open scheme-gated destinations: neither the
        // system browser nor the backend-resolved URL.
        for url in [
            "javascript:alert%281%29",
            "file:///C:/private.txt",
            "data:text/html,payload",
        ] {
            {
                let (x, y) = rt.find(url).unwrap();
                rt.physical_input(rune::PhysicalInput::Modifiers(Mods {
                    ctrl: true,
                    ..Mods::default()
                }));
                rt.frame(0.0);
                rt.pointer_down(x, y);
                rt.pointer_up(x, y);
                rt.frame(0.02);
                rt.physical_input(rune::PhysicalInput::Modifiers(Mods::default()));
                rt.frame(0.0);
            }
            {
                let (x, y) = rt.find(url).unwrap();
                rune_theme_codenomad::markdown::middle_click(&mut rt, x, y);
                rt.frame(0.02);
            }
            assert!(rt.take_url_requests().is_empty(), "{url}");
            assert_eq!(
                rt.state
                    .files
                    .as_ref()
                    .unwrap()
                    .reader
                    .target()
                    .unwrap()
                    .path,
                "markup.md",
                "{url}"
            );
        }
        // Ctrl/Cmd and middle clicks open the backend-resolved URL externally.
        let external = format!("{}notes.md", http.backend.base);
        {
            let (x, y) = rt.find("./notes.md").unwrap();
            rt.physical_input(rune::PhysicalInput::Modifiers(Mods {
                ctrl: true,
                ..Mods::default()
            }));
            rt.frame(0.0);
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.02);
            rt.physical_input(rune::PhysicalInput::Modifiers(Mods::default()));
            rt.frame(0.0);
            assert_eq!(rt.take_url_requests(), [external.clone()]);
        }
        {
            let (x, y) = rt.find("./notes.md").unwrap();
            rune_theme_codenomad::markdown::middle_click(&mut rt, x, y);
            rt.frame(0.02);
            assert_eq!(rt.take_url_requests(), [external]);
        }
        // Shift and Alt clicks never activate a reader link.
        for mods in [
            Mods {
                shift: true,
                ..Mods::default()
            },
            Mods {
                alt: true,
                ..Mods::default()
            },
        ] {
            let (x, y) = rt.find("./notes.md").unwrap();
            rt.physical_input(rune::PhysicalInput::Modifiers(mods));
            rt.frame(0.0);
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.02);
            rt.physical_input(rune::PhysicalInput::Modifiers(Mods::default()));
            rt.frame(0.0);
            assert!(rt.take_url_requests().is_empty());
        }
        // A plain click on the pure anchor is a no-op and settles the selection
        // the modified clicks started, so the navigation below still activates.
        click(&mut rt, "#reader");
        assert!(rt.take_url_requests().is_empty());
        assert_eq!(
            rt.state
                .files
                .as_ref()
                .unwrap()
                .reader
                .target()
                .unwrap()
                .path,
            "markup.md"
        );
        // A plain click opens the relative destination in the reader itself.
        click(&mut rt, "./notes.md");
        assert!(rt.take_url_requests().is_empty());
        rt.update_if(|state, _| state.files.as_mut().unwrap().poll(20.0));
        http.request("GET", "notes.md")
            .await
            .preview("notes.md", "bm90ZXM=", Some("v1"))
            .await;
        settle(&mut rt).await;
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
        assert!(rt.take_url_requests().is_empty());
        http.quiet().await;
    });
}

#[test]
fn rejected_external_destinations_do_not_fall_back_to_the_backend_link_url() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let mut rt = runtime(http.ui(Store::default(), "markdown-fallback"));
        markup(&mut rt, &http).await;
        let destinations = [
            "http://alice:demo@evil.example/",
            "https://a..b.com/",
            "mailto://evil.example/a@b",
            "mailto:a@b%00",
            "#reader",
            "../../escape.md",
            "./notes.md",
        ];
        let markdown = destinations
            .iter()
            .enumerate()
            .map(|(i, url)| format!("[destination{i}]({url})"))
            .collect::<Vec<_>>()
            .join("\n\n");
        rt.update(|state, _| {
            let ui = state.files.as_mut().unwrap();
            let scope = ui.document.scope();
            ui.document.input(scope).text = markdown;
            ui.document.changed(scope);
        });
        for _ in 0..30 {
            rt.frame(0.02);
        }
        let gestures: [(&str, fn(&mut Runtime<State>, &str)); 2] = [
            ("ctrl", |rt, url| {
                let (x, y) = rt.find(url).unwrap();
                rt.physical_input(rune::PhysicalInput::Modifiers(Mods {
                    ctrl: true,
                    ..Mods::default()
                }));
                rt.frame(0.0);
                rt.pointer_down(x, y);
                rt.pointer_up(x, y);
                rt.frame(0.02);
                rt.physical_input(rune::PhysicalInput::Modifiers(Mods::default()));
                rt.frame(0.0);
            }),
            ("middle", |rt, url| {
                let (x, y) = rt.find(url).unwrap();
                rune_theme_codenomad::markdown::middle_click(rt, x, y);
                rt.frame(0.02);
            }),
        ];
        let still_on_markup = |rt: &Runtime<State>| {
            assert_eq!(
                rt.state
                    .files
                    .as_ref()
                    .unwrap()
                    .reader
                    .target()
                    .unwrap()
                    .path,
                "markup.md"
            );
        };
        // External gestures never reach the backend-resolved URL for rejected
        // destinations, anchors or escapes: neither gesture opens anything.
        for url in &destinations[..destinations.len() - 1] {
            for (gesture, activate) in gestures {
                activate(&mut rt, url);
                assert!(rt.take_url_requests().is_empty(), "{gesture} {url}");
                still_on_markup(&rt);
            }
        }
        // An in-scope relative link still opens the backend-resolved URL.
        let external = format!("{}notes.md", http.backend.base);
        for (gesture, activate) in gestures {
            activate(&mut rt, "./notes.md");
            assert_eq!(rt.take_url_requests(), [external.clone()], "{gesture}");
            still_on_markup(&rt);
        }
        http.quiet().await;
    });
}

#[test]
fn following_a_reader_link_keeps_the_files_panel_preview_semantics() {
    crate::platform::block_on(async {
        use base64::Engine;
        let encode = base64::engine::general_purpose::STANDARD;
        let http = http::Http::new().await;
        let mut rt = runtime(http.ui(Store::default(), "markdown-preview-kind"));
        let preview_kind = |rt: &Runtime<State>| rt.state.files.as_ref().unwrap().session_preview();
        async fn follow(rt: &mut Runtime<State>, http: &http::Http) {
            click(rt, "./notes.md");
            assert!(rt.take_url_requests().is_empty());
            rt.update_if(|state, _| state.files.as_mut().unwrap().poll(20.0));
            http.request("GET", "notes.md")
                .await
                .preview("notes.md", "bm90ZXM=", Some("v1"))
                .await;
            settle(rt).await;
        }
        // An ordinary Files-panel preview stays ordinary across in-reader navigation.
        open(
            &mut rt,
            &http,
            "markup.md",
            &encode.encode("[notes](./notes.md)"),
        )
        .await;
        assert!(!preview_kind(&rt));
        follow(&mut rt, &http).await;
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
        assert!(
            !preview_kind(&rt),
            "a linked file must not become a session preview"
        );

        // A session preview stays one across in-reader navigation.
        rt.update(|state, _| {
            assert!(state.files.as_mut().unwrap().open_session_path_at(
                "/private".into(),
                "markup.md".into(),
                None,
            ));
        });
        rt.update_if(|state, _| state.files.as_mut().unwrap().poll(20.0));
        http.request("GET", "markup.md")
            .await
            .preview(
                "markup.md",
                &encode.encode("[notes](./notes.md)"),
                Some("v1"),
            )
            .await;
        settle(&mut rt).await;
        assert!(preview_kind(&rt));
        follow(&mut rt, &http).await;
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
        assert!(
            preview_kind(&rt),
            "a session preview must stay a session preview"
        );
        http.quiet().await;
    });
}

#[test]
fn reader_links_resolve_from_the_document_directory_within_the_browsing_scope() {
    crate::platform::block_on(async {
        use base64::Engine;
        let encode = base64::engine::general_purpose::STANDARD;
        let http = http::Http::new().await;
        let mut rt = runtime(http.ui(Store::default(), "markdown-relative"));
        // The flat `request` helper asserts unencoded query values; nested paths need `accept`.
        rt.update(|state, _| state.files.as_mut().unwrap().open("docs/api.md".into()));
        rt.update_if(|state, _| state.files.as_mut().unwrap().poll(20.0));
        let request = http.accept().await;
        assert!(
            request
                .header
                .contains("path=docs%2Fapi.md&directory=%2Fprivate"),
            "{}",
            request.header
        );
        request
            .preview(
                "docs/api.md",
                &encode.encode("[escape](../../escape.md)\n\n[auth](./auth.md)"),
                Some("v1"),
            )
            .await;
        settle(&mut rt).await;

        // `..` past the browsed directory never opens anything.
        click(&mut rt, "../../escape.md");
        assert!(rt.take_url_requests().is_empty());
        assert_eq!(
            rt.state
                .files
                .as_ref()
                .unwrap()
                .reader
                .target()
                .unwrap()
                .path,
            "docs/api.md"
        );

        // A link beside the document opens within the reader, from the document's directory.
        click(&mut rt, "./auth.md");
        assert!(rt.take_url_requests().is_empty());
        rt.update_if(|state, _| state.files.as_mut().unwrap().poll(20.0));
        let request = http.accept().await;
        assert!(
            request
                .header
                .contains("path=docs%2Fauth.md&directory=%2Fprivate"),
            "{}",
            request.header
        );
        request
            .preview(
                "docs/auth.md",
                &encode.encode("[root](../root.md#L2)"),
                Some("v1"),
            )
            .await;
        settle(&mut rt).await;
        assert_eq!(
            rt.state
                .files
                .as_ref()
                .unwrap()
                .reader
                .target()
                .unwrap()
                .path,
            "docs/auth.md"
        );

        // A parent link falls back to the browsed directory; a line anchor opens source.
        click(&mut rt, "../root.md#L2");
        assert!(rt.take_url_requests().is_empty());
        rt.update_if(|state, _| state.files.as_mut().unwrap().poll(20.0));
        let request = http.accept().await;
        assert!(
            request.header.contains("path=root.md&directory=%2Fprivate"),
            "{}",
            request.header
        );
        request
            .preview("root.md", &encode.encode("root"), Some("v1"))
            .await;
        settle(&mut rt).await;
        let files = rt.state.files.as_ref().unwrap();
        assert_eq!(files.reader.target().unwrap().path, "root.md");
        assert!(
            files.presentation.source,
            "a line anchor opens the source at the line"
        );
        http.quiet().await;
    });
}

#[test]
fn departed_markdown_callbacks_cannot_open_urls_for_a_new_document_or_screen() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let mut rt = runtime(http.ui(Store::default(), "markdown-ownership"));
        markup(&mut rt, &http).await;
        let departed = document_link(&rt.state);
        rt.update(|state, _| state.files.as_mut().unwrap().open("second.md".into()));
        rt.update(|state, tx| departed(state, REMOTE, tx));
        assert!(rt.take_url_requests().is_empty());
        rt.update_if(|state, _| state.files.as_mut().unwrap().poll(20.0));
        http.request("GET", "second.md")
            .await
            .preview("second.md", "c2Vjb25k", Some("v1"))
            .await;
        settle(&mut rt).await;
        let departed = document_link(&rt.state);
        rt.update(|state, _| state.renew_scope());
        rt.update(|state, tx| departed(state, REMOTE, tx));
        assert!(rt.take_url_requests().is_empty());
        let hidden = document_link(&rt.state);
        rt.update(|state, _| state.files.as_mut().unwrap().presentation.source = true);
        rt.update(|state, tx| hidden(state, REMOTE, tx));
        assert!(rt.take_url_requests().is_empty());
        rt.update(|state, _| state.files.as_mut().unwrap().presentation.source = false);
        let departed = document_link(&rt.state);
        rt.update(|state, _| state.files.as_mut().unwrap().close_reader());
        rt.update(|state, tx| departed(state, REMOTE, tx));
        assert!(rt.take_url_requests().is_empty());
        http.quiet().await;
    });
}

#[test]
fn refresh_keeps_shown_links_until_different_text_is_published() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let mut rt = runtime(http.ui(Store::default(), "markdown-refresh"));
        markup(&mut rt, &http).await;
        let shown = document_link(&rt.state);
        for changed in [false, true] {
            rt.update(|state, _| state.files.as_mut().unwrap().reader.refresh());
            rt.update_if(|state, _| state.files.as_mut().unwrap().poll(20.0));
            let request = http.request("GET", "markup.md").await;
            rt.update(|state, tx| shown(state, REMOTE, tx));
            assert_eq!(
                rt.take_url_requests(),
                [REMOTE],
                "retained display during read"
            );
            if changed {
                // [later](https://example.invalid/later)
                request
                    .preview(
                        "markup.md",
                        "W2xhdGVyXShodHRwczovL2V4YW1wbGUuaW52YWxpZC9sYXRlcik=",
                        Some("v2"),
                    )
                    .await;
            } else {
                request
                    .reply(500, serde_json::json!({"error":"fixture"}))
                    .await;
            }
            settle(&mut rt).await;
            rt.update(|state, tx| shown(state, REMOTE, tx));
            assert_eq!(
                rt.take_url_requests(),
                if changed { vec![] } else { vec![REMOTE] }
            );
        }
        click(&mut rt, "https://example.invalid/later");
        assert_eq!(rt.take_url_requests(), ["https://example.invalid/later"]);
        http.quiet().await;
    });
}

#[test]
fn rendered_scroll_survives_switching_project_tabs_and_disk_refresh() {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    crate::platform::block_on(async {
        let http_a = http::Http::new().await;
        let http_b = http::Http::new().await;
        let mut rt = shell_runtime(http_a.ui(Store::default(), "tab-a"));
        rt.update(|s, _| s.workspace.as_mut().unwrap().mark_ready());

        let doc_a = STANDARD.encode(format!(
            "# Project A\n\n{}",
            "Long document paragraph A.\n\n".repeat(180)
        ));
        let doc_b = STANDARD.encode(format!(
            "# Project B\n\n{}",
            "Long document paragraph B.\n\n".repeat(180)
        ));
        let offset = |rt: &Runtime<State>| {
            rt.state
                .files
                .as_ref()
                .unwrap()
                .presentation
                .rendered_scroll
                .offset()
        };

        open(&mut rt, &http_a, "doc-a.md", &doc_a).await;
        rt.update(|_, tx| tx.scroll_to_y("file-rendered-scroll", 350.0));
        for _ in 0..30 {
            rt.frame(0.02);
        }
        assert_eq!(offset(&rt), 350.0);

        // Switch to a blank tab without any Markdown open, then back + disk refresh.
        rt.update(|s, tx| crate::workspace::new_tab(s, tx));
        for _ in 0..10 {
            rt.frame(0.02);
        }
        assert!(rt.state.files.is_none());
        rt.update(|s, tx| crate::workspace::select_index(s, 0, tx));
        rt.update_if(|s, _| s.files.as_mut().unwrap().poll(20.0));
        http_a
            .request("GET", "doc-a.md")
            .await
            .preview("doc-a.md", &doc_a, Some("v2"))
            .await;
        settle(&mut rt).await;
        assert_eq!(offset(&rt), 350.0);

        // Open a second project tab with its own rendered Markdown at a different scroll offset.
        rt.update(|s, tx| crate::workspace::select_index(s, 1, tx));
        let mut ui_b = http_b.ui(Store::default(), "tab-b");
        ui_b.set_shell_managed(true);
        rt.update(|s, _| {
            let project_b = crate::catalog::Project {
                id: http_b.backend.workspace.clone(),
                path: "/private-b".into(),
                temporary: false,
            };
            s.screen.launcher_mut().unwrap().project = Some(project_b.clone());
            crate::workspace::opened(s, &project_b);
            crate::workspace::bound(s, &http_b.backend);
            s.files = Some(ui_b);
            s.phase = crate::Phase::Ready;
            s.show_chat();
        });
        for _ in 0..10 {
            rt.frame(0.02);
        }
        open(&mut rt, &http_b, "doc-b.md", &doc_b).await;
        rt.update(|_, tx| tx.scroll_to_y("file-rendered-scroll", 110.0));
        for _ in 0..30 {
            rt.frame(0.02);
        }
        assert_eq!(offset(&rt), 110.0);

        // Return to tab 0 and confirm its offset survives both the competing tab and disk refresh.
        rt.update(|s, tx| crate::workspace::select_index(s, 0, tx));
        rt.update_if(|s, _| s.files.as_mut().unwrap().poll(20.0));
        http_a
            .request("GET", "doc-a.md")
            .await
            .preview("doc-a.md", &doc_a, Some("v3"))
            .await;
        settle(&mut rt).await;
        assert_eq!(offset(&rt), 350.0);

        // Return to tab 1 and confirm its offset was preserved independently as well.
        rt.update(|s, tx| crate::workspace::select_index(s, 1, tx));
        rt.update_if(|s, _| s.files.as_mut().unwrap().poll(20.0));
        http_b
            .request("GET", "doc-b.md")
            .await
            .preview("doc-b.md", &doc_b, Some("v2"))
            .await;
        settle(&mut rt).await;
        assert_eq!(offset(&rt), 110.0);

        http_a.quiet().await;
        http_b.quiet().await;
    });
}
