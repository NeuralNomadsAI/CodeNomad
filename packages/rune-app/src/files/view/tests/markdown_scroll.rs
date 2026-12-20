use super::*;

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
                .scroll_y()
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
