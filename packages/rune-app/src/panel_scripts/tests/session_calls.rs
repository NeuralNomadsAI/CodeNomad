use super::*;

fn mounted(http: &Http, permission: &str, script: &str) -> State {
    let mut s = crate::init();
    s.panel_scripts.attach(Some(&http.backend));
    poll(&mut s, 0.0, &mut Tx::default());
    let package = Package {
        id: "demo.calls".into(),
        digest: "reviewed".into(),
        enabled: true,
        permissions: vec!["session.context".into(), permission.into()],
        ..Package::default()
    };
    s.panel_scripts
        .start_for_test(&package, vec![("init.js".into(), script.into())], &s.wake);
    s.panel_scripts.active = Some(package.id);
    s
}

fn script(s: &State) -> &codenomad_panel_script::Script {
    s.panel_scripts.active_panel().unwrap().panel.script()
}

async fn result(s: &mut State) -> String {
    wait(async {
        loop {
            poll(s, 1.0, &mut Tx::default());
            let value = script(s).query("result", []).unwrap();
            if let Some(result) = value.as_str().filter(|v| !v.is_empty()) {
                return result.to_owned();
            }
            tokio::task::yield_now().await;
        }
    })
    .await
}

#[test]
fn cited_prefill_cannot_edit_the_next_conversations_draft() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut s = mounted(
            &http,
            "composer.prefill",
            r#"
            const cn = require("@codenomad");
            let result = "";
            cn.composer.prefill({text:"Refine {{1}}", refs:[{
                messageID:"msg_1", part:0, index:0, digest:"a".repeat(64)
            }]}).then(value => result = String(value));
            module.exports = { result() { return result; }, render() { return null; } };
        "#,
        );
        let pending = http.accept().await;
        assert_eq!(pending.body["method"], "composer.references");
        assert_eq!(pending.body["sessionID"], http.backend.session);
        let mut next = http.backend.clone();
        next.session = "next".into();
        s.panel_scripts.bind(Some(&next));
        s.draft = rune::TextEdit::new("other draft");
        poll(&mut s, 0.5, &mut Tx::default());
        pending
            .reply(200, json!({"paths":["images/first.png"]}))
            .await;
        let status = result(&mut s).await;
        assert_eq!(s.draft.text, "other draft", "prefill returned {status}");
        assert_eq!(status, "cancelled");
    });
}

#[test]
fn a_preview_link_does_not_report_success_when_another_tab_owns_it() {
    platform::block_on(async {
        let mut http = Http::new().await;
        http.backend.session = "direct-session".into();
        let mut s = mounted(
            &http,
            "panel.links",
            r#"
            const cn = require("@codenomad");
            let result = "";
            module.exports = {
                open() { cn.links.open({preview:"https://example.test/new"}).then(v => result = String(v)); },
                result() { return result; },
                render() { return null; }
            };
        "#,
        );
        let sid = crate::preview::active_session_id(&s).unwrap();
        s.preview.owners.request(&sid, "main", "other-tab", None);
        s.preview.sessions.insert(
            sid.clone(),
            crate::preview::SessionPreview::new("https://example.test/old".into(), false),
        );
        script(&s).call("open", []).unwrap();
        let status = result(&mut s).await;
        assert!(crate::preview::conflict_for_active(&s).is_some());
        assert_eq!(
            s.preview.sessions[&sid].target_url,
            "https://example.test/old"
        );
        assert_eq!(status, "unavailable");
    });
}

#[test]
fn a_late_http_frame_cannot_replace_the_newer_displayed_frame() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut s = mounted(
            &http,
            "integration.viewport",
            r#"
            const cn = require("@codenomad");
            let result = "";
            module.exports = {
                frame() {
                    result = "";
                    cn.viewport.frame({integration:"usd"}).then(v => result = String(v.frame_seq));
                },
                reset() { result = ""; },
                result() { return result; },
                render() { return null; }
            };
        "#,
        );
        script(&s).call("frame", []).unwrap();
        let first = http.accept().await;
        script(&s).call("frame", []).unwrap();
        let second = http.accept().await;
        for (request, seq) in [(second, 2), (first, 1)] {
            assert!(
                request
                    .header
                    .starts_with("POST /api/panel-scripts/demo.calls/viewport-frame ")
            );
            script(&s).call("reset", []).unwrap();
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\
                 x-frame-format: rgba8\r\nx-frame-width: 1\r\nx-frame-height: 1\r\nx-frame-seq: {seq}\r\n\r\n"
            );
            request.send(&header, &[seq, 0, 0, 255]).await;
            let arrived = result(&mut s).await;
            let panel = s.panel_scripts.active_panel().unwrap();
            let displayed = panel.lent.shared.viewport_rgba.lock().unwrap()["usd"].2;
            assert_eq!(displayed, 2, "reply {arrived} regressed the live surface");
        }
    });
}
