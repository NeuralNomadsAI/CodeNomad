use super::*;

#[test]
fn settings_renewed_connection_authenticates_git_reads_with_the_new_cookie() {
    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        let mut previous = prefs.backend.take().unwrap();
        previous.workspace = "project".into();
        previous.session = "session".into();
        attest(&listener, &previous, "fixture-profile").await;
        let mut renewed = Backend::unauthenticated(&previous.base).unwrap();
        renewed.workspace.clone_from(&previous.workspace);
        renewed.session.clone_from(&previous.session);
        let login = renewed.clone();
        let (signed_in, receipt) = bounded(1);
        platform::spawn(async move {
            signed_in
                .send(login.sign_in("operator", "new-fixture-password").await)
                .await
                .unwrap();
        });
        request(&listener)
            .await
            .reply_with_headers(
                200,
                json!({"ok":true}),
                "Set-Cookie: fixture=renewed; Path=/\r\n",
            )
            .await;
        receipt.recv().await.unwrap().unwrap();
        attest(&listener, &renewed, "fixture-profile").await;
        let mut root = crate::init();
        crate::git::connected(&mut root, &previous);
        crate::git::set_mode(&mut root, crate::git::Mode::History);
        crate::git::connected(&mut root, &renewed);
        assert!(crate::git::mode(&root) == crate::git::Mode::History);
        crate::git::show(&mut root, true);
        crate::git::online(&mut root, true);
        for _ in 0..2 {
            let read = request(&listener).await;
            assert!(read.first.starts_with("GET "));
            assert!(
                read.headers
                    .to_ascii_lowercase()
                    .contains("\r\ncookie: fixture=renewed\r\n")
            );
            read.reply(503, json!({})).await;
        }
    });
}

#[test]
fn closing_project_without_conversation_uses_the_renewed_cookie() {
    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        let previous = prefs.backend.take().unwrap();
        attest(&listener, &previous, "fixture-profile").await;
        let renewed = Backend::unauthenticated(&previous.base).unwrap();
        let login = renewed.clone();
        let (signed_in, receipt) = bounded(1);
        platform::spawn(async move {
            signed_in
                .send(login.sign_in("operator", "new-fixture-password").await)
                .await
                .unwrap();
        });
        request(&listener)
            .await
            .reply_with_headers(200, json!({}), "Set-Cookie: fixture=renewed; Path=/\r\n")
            .await;
        receipt.recv().await.unwrap().unwrap();
        attest(&listener, &renewed, "fixture-profile").await;
        let mut root = crate::init();
        let mut launcher = crate::launcher::Launcher::fixture();
        let project = crate::catalog::Project {
            id: "project".into(),
            path: "C:/fixture".into(),
            temporary: false,
        };
        launcher.project = Some(project.clone());
        launcher.connection = Some(previous);
        launcher.server_id = Some("fixture-profile".into());
        root.screen = crate::Screen::Launcher(Box::new(launcher));
        root.workspace = Some(crate::workspace::Ui::new());
        crate::workspace::opened(&mut root, &project);
        let key = root.workspace.as_ref().unwrap().active_key().to_owned();
        root.screen.launcher_mut().unwrap().connection = Some(renewed);
        crate::workspace::connected(&mut root);
        crate::workspace::renew_connection(&mut root);
        let mut runtime = rune::Runtime::new(
            root,
            crate::view,
            (1100.0, 760.0),
            rune::Env::new(false, 1.0),
        );
        runtime.update(|s, tx| crate::workspace::close(s, &key, tx));
        let close = request(&listener).await;
        assert_eq!(close.first, "DELETE /api/workspaces/project HTTP/1.1");
        assert!(
            close
                .headers
                .to_ascii_lowercase()
                .contains("\r\ncookie: fixture=renewed\r\n")
        );
        close.reply(200, json!({})).await;
    });
}

#[test]
fn settings_stale_401_does_not_displace_the_current_connection() {
    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        let backend = prefs.backend.as_ref().unwrap();
        let expired = Backend::unauthenticated(&backend.base).unwrap();
        let mut root = crate::init();
        *root.settings.shared.borrow_mut() = std::mem::take(&mut prefs);
        root.phase = crate::Phase::Ready;
        let (out, events) = bounded(1);
        root.incoming = Some(events);
        out.send(Event::authentication_required(expired))
            .await
            .unwrap();
        crate::poll_chat(&mut root, 1);
        assert!(root.phase == crate::Phase::Ready);
        assert!(!crate::chat::authentication::retry(&mut root));
        assert!(
            timeout(Duration::from_millis(100), listener.accept())
                .await
                .is_err()
        );
    });
}

#[test]
fn settings_initial_direct_login_401_requests_confirmation_instead_of_replaying_credentials() {
    assert_initial_direct_confirmation(false);
}

#[test]
fn settings_initial_direct_attestation_401_requests_confirmation_before_binding() {
    assert_initial_direct_confirmation(true);
}

fn assert_initial_direct_confirmation(after_login: bool) {
    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        let mut target = prefs.backend.take().unwrap();
        target.workspace = "project".into();
        target.session = "session".into();
        let (out, events) = bounded(2);
        let (_commands, incoming) = bounded(1);
        platform::spawn(async move {
            crate::transport::authenticate_and_run(
                target,
                "expired-fixture".into(),
                None,
                out,
                incoming,
                Arc::new(|| {}),
            )
            .await;
        });
        let login = request(&listener).await;
        assert_eq!(login.first, "POST /api/auth/login HTTP/1.1");
        if after_login {
            login.reply(200, json!({})).await;
            let meta = request(&listener).await;
            assert_eq!(meta.first, "GET /api/meta HTTP/1.1");
            meta.reply(401, json!({})).await;
        } else {
            login.reply(401, json!({})).await;
        }
        let mut root = crate::init();
        root.incoming = Some(events);
        wait_until(|| {
            crate::poll_chat(&mut root, 8);
            root.phase == crate::Phase::Failed
        })
        .await;
        assert!(crate::settings::bound_backend(&root).is_none());
        let status = request(&listener).await;
        assert_eq!(status.first, "GET /api/auth/status HTTP/1.1");
        status.reply(200, json!({"authenticated":false})).await;
        wait_until(|| crate::chat::authentication::poll(&mut root)).await;
        assert!(crate::chat::authentication::dialog(&root).is_some());
        assert!(
            timeout(Duration::from_millis(100), listener.accept())
                .await
                .is_err()
        );
    });
}

#[test]
fn settings_launcher_retry_accepts_password_with_project_open() {
    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        let backend = prefs.backend.take().unwrap();
        let mut root = crate::init();
        let mut launcher = crate::launcher::Launcher::fixture();
        launcher.project = Some(crate::catalog::Project {
            id: "project".into(),
            path: "C:/fixture".into(),
            temporary: false,
        });
        launcher.connection = Some(backend.clone());
        root.screen = crate::Screen::Chat {
            launcher: Some(Box::new(launcher)),
        };
        let (out, incoming) = bounded(2);
        root.incoming = Some(incoming);
        out.send(Event::authentication_required(backend))
            .await
            .unwrap();
        crate::poll_chat(&mut root, 2);

        let mut runtime = rune::Runtime::new(
            root,
            crate::view,
            (1100.0, 760.0),
            rune::Env::new(false, 1.0),
        );
        runtime.update(crate::retry_connection);
        runtime.frame(0.0);
        let (x, y) = runtime.find("server-password").unwrap();
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        runtime.frame(0.02);
        runtime.paste("isolated-fixture-password");
        runtime.frame(0.02);
        assert_eq!(
            runtime.state.screen.launcher().unwrap().password.text,
            "isolated-fixture-password"
        );
        runtime.update(crate::launcher::connect);
        let request = request(&listener).await;
        assert_eq!(request.first, "POST /api/auth/login HTTP/1.1");
        assert_eq!(request.body["password"], "isolated-fixture-password");
        request.reply(503, json!({})).await;
    });
}
