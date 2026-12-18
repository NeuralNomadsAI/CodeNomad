use super::super::*;

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn detached_files_and_git_invalidate_after_stream_reconnect() {
    crate::platform::block_on(async {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        async fn read_http_head(stream: &mut tokio::net::TcpStream) -> String {
            let mut bytes = Vec::with_capacity(512);
            let mut chunk = [0u8; 512];
            while !bytes.windows(4).any(|w| w == b"\r\n\r\n") && bytes.len() < 8192 {
                let n = stream.read(&mut chunk).await.unwrap_or(0);
                if n == 0 {
                    break;
                }
                bytes.extend_from_slice(&chunk[..n]);
            }
            String::from_utf8_lossy(&bytes).into_owned()
        }

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}/", listener.local_addr().unwrap());
        let (drop_first_tx, drop_first_rx) = tokio::sync::oneshot::channel::<()>();
        let (allow_second_tx, allow_second_rx) = tokio::sync::oneshot::channel::<()>();
        let (drop_second_tx, drop_second_rx) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(async move {
            let mut drop_first = Some(drop_first_rx);
            let mut allow_second = Some(allow_second_rx);
            let mut drop_second = Some(drop_second_rx);
            let mut sse_count = 0usize;
            let mut workspaces_count = 0usize;
            while let Ok((mut stream, _)) = listener.accept().await {
                let header = read_http_head(&mut stream).await;
                if header.starts_with("GET /api/events") {
                    sse_count += 1;
                    if sse_count == 1 {
                        let _ = stream
                            .write_all(
                                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\ndata: {\"type\":\"server.connected\"}\n\n",
                            )
                            .await;
                        let _ = stream.flush().await;
                        if let Some(rx) = drop_first.take() {
                            tokio::spawn(async move {
                                let _ = rx.await;
                                let _ = stream.shutdown().await;
                            });
                        }
                    } else if sse_count == 2 {
                        if let Some(rx) = allow_second.take() {
                            let _ = rx.await;
                        }
                        let _ = stream
                            .write_all(
                                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\ndata: {\"type\":\"server.connected\"}\n\n",
                            )
                            .await;
                        let _ = stream.flush().await;
                        if let Some(rx) = drop_second.take() {
                            tokio::spawn(async move {
                                let _ = rx.await;
                                let _ = stream.shutdown().await;
                            });
                        }
                    } else {
                        let _ = stream
                            .write_all(
                                b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                            )
                            .await;
                        let _ = stream.flush().await;
                    }
                } else if header.starts_with("GET /api/workspaces ") {
                    workspaces_count += 1;
                    if workspaces_count == 2 {
                        let _ = stream
                            .write_all(
                                b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                            )
                            .await;
                        let _ = stream.shutdown().await;
                    } else {
                        let body =
                            b"[{\"id\":\"header-windows\",\"location\":{\"directory\":\"/repo\"}}]";
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(resp.as_bytes()).await;
                        let _ = stream.write_all(body).await;
                        let _ = stream.shutdown().await;
                    }
                } else {
                    let body = b"{\"data\":[]}";
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                    let _ = stream.write_all(body).await;
                    let _ = stream.shutdown().await;
                }
            }
        });

        let mut s = workspace_state(2);
        let root_backend = Backend::unauthenticated(&address).unwrap();
        let backend = Backend {
            workspace: "header-windows".into(),
            session: "session".into(),
            ..root_backend.clone()
        };
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(root_backend.clone());
        }
        workspace::bound(&mut s, &backend);
        crate::files::bind(&mut s, &backend);
        let files = s.files.as_mut().unwrap();
        files.online(true);
        files.activate(true);
        files.show(true);
        let initial = files.tree.take_refresh();
        assert_eq!(initial.len(), 1);
        for read in initial {
            assert!(files.tree.complete(read, Ok(vec![]), Ok));
        }
        assert!(files.tree.take_refresh().is_empty());
        crate::git::connected(&mut s, &backend);
        let mut rt = project_runtime(s);

        // Close active session so Files and Git run in detached mode; consume the handoff refresh first,
        // then move tab 0 to a cached background tab before verifying real SSE offline -> reconnect invalidation.
        send_key(&mut rt, Key::Command('w'), primary_mods(true));
        assert!(rt.state.screen.is_launcher());
        let handoff = rt.state.files.as_mut().unwrap().tree.take_refresh();
        assert!(!handoff.is_empty());
        for read in handoff {
            assert!(
                rt.state
                    .files
                    .as_mut()
                    .unwrap()
                    .tree
                    .complete(read, Ok(vec![]), Ok)
            );
        }
        assert!(
            rt.state
                .files
                .as_mut()
                .unwrap()
                .tree
                .take_refresh()
                .is_empty()
        );
        rt.state.screen.launcher_mut().unwrap().pending = false;
        send_key(&mut rt, Key::Command(']'), primary_mods(false));
        assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 1);

        // Attach the real SSE CatalogueWatch now and step through gen=1 (online), gen=2 (offline), gen=3 (reconnected).
        let (watch, task) = codenomad_client::stream::CatalogueWatch::new(
            root_backend.clone(),
            rt.state.wake.clone(),
        );
        crate::platform::spawn(task);
        let launcher = rt.state.screen.launcher_mut().unwrap();
        launcher.connection = Some(root_backend);
        launcher.catalogue_watch = Some(watch);

        async fn wait_gen(rt: &mut Runtime<State>, target: u64) {
            for _ in 0..300 {
                rt.update(|s, tx| {
                    let _ = crate::launcher::poll(s, tx);
                });
                if rt
                    .state
                    .screen
                    .launcher()
                    .is_some_and(|l| l.workspace_stream_generation == target)
                {
                    return;
                }
                crate::platform::sleep(std::time::Duration::from_millis(10)).await;
            }
            panic!("timed out waiting for workspace_stream_generation == {target}");
        }

        wait_gen(&mut rt, 1).await;
        for _ in 0..300 {
            rt.update(|s, tx| {
                let _ = crate::launcher::poll(s, tx);
            });
            if rt
                .state
                .screen
                .launcher()
                .is_some_and(crate::launcher::Launcher::workspace_stream_online)
            {
                break;
            }
            crate::platform::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(
            rt.state
                .screen
                .launcher()
                .is_some_and(crate::launcher::Launcher::workspace_stream_online)
        );
        // Consume the gen=1 connection revalidation on tab 0 before disconnecting.
        send_key(&mut rt, Key::Command('['), primary_mods(false));
        assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 0);
        let gen1_reads = rt.state.files.as_mut().unwrap().tree.take_refresh();
        assert!(!gen1_reads.is_empty());
        for read in gen1_reads {
            assert!(
                rt.state
                    .files
                    .as_mut()
                    .unwrap()
                    .tree
                    .complete(read, Ok(vec![]), Ok)
            );
        }
        assert!(
            rt.state
                .files
                .as_mut()
                .unwrap()
                .tree
                .take_refresh()
                .is_empty()
        );
        send_key(&mut rt, Key::Command(']'), primary_mods(false));
        assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 1);

        let _ = drop_first_tx.send(());
        wait_gen(&mut rt, 2).await;
        // Verify tab 0 actually transitioned offline on gen=2 before reconnecting.
        send_key(&mut rt, Key::Command('['), primary_mods(false));
        assert_eq!(crate::git::fixture_online(&rt.state), Some(false));
        send_key(&mut rt, Key::Command(']'), primary_mods(false));
        let _ = allow_second_tx.send(());
        wait_gen(&mut rt, 3).await;
        for _ in 0..300 {
            rt.update(|s, tx| {
                let _ = crate::launcher::poll(s, tx);
            });
            if rt
                .state
                .screen
                .launcher()
                .is_some_and(crate::launcher::Launcher::workspace_stream_online)
            {
                break;
            }
            crate::platform::sleep(std::time::Duration::from_millis(10)).await;
        }
        rt.state.screen.launcher_mut().unwrap().pending = false;

        // Switch back to tab 0: real SSE reconnect reconciled workspace existence, invalidated detached Files and restored Git online.
        send_key(&mut rt, Key::Command('['), primary_mods(false));
        assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 0);
        assert_eq!(crate::git::fixture_online(&rt.state), Some(true));
        let files = rt.state.files.as_mut().unwrap();
        files.show(true);
        files.activate(true);
        assert!(!files.tree.take_refresh().is_empty());

        // Reconciling with opened_after omits a newly opened workspace from Stopped,
        // whereas any pre-existing detached workspace (including one closed during reconcile) stops when absent from live.
        let empty = std::collections::HashSet::new();
        let no_opened = std::collections::HashSet::new();
        let opened_after: std::collections::HashSet<String> = ["header-windows".into()].into();
        assert!(crate::workspace::reconcile_detached_online(
            &mut rt.state,
            &opened_after,
            Some(&empty),
        ));
        assert!(!rt.state.files.as_ref().unwrap().stopped);
        assert!(crate::workspace::reconcile_detached_online(
            &mut rt.state,
            &no_opened,
            Some(&empty),
        ));
        assert!(rt.state.files.as_ref().unwrap().stopped);

        // Subsequent 401 on the detached SSE observer surfaces authentication_required on the launcher.
        let _ = drop_second_tx.send(());
        for _ in 0..300 {
            rt.update(|s, tx| {
                let _ = crate::launcher::poll(s, tx);
            });
            if rt
                .state
                .screen
                .launcher()
                .is_some_and(|l| l.authentication_required)
            {
                break;
            }
            crate::platform::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(
            rt.state
                .screen
                .launcher()
                .is_some_and(|l| l.authentication_required)
        );
        server.abort();
    });
}
