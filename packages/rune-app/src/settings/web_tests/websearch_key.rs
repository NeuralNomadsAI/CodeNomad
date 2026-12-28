//! The Web search key is typed whatever the host says of saved servers and their secrets.
use super::super::{providers::Target, responsive::Section, web::open_section};
use super::{click_key, inline_runtime};
use crate::{State, backend::Backend, platform};
use serde_json::json;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::SeqCst},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

#[test]
fn a_host_without_saved_servers_still_opens_the_web_search_key_field() {
    let listener = platform::block_on(TcpListener::bind("127.0.0.1:0")).unwrap();
    let base = format!("http://{}/", listener.local_addr().unwrap());
    let host_answered = Arc::new(AtomicBool::new(false));
    let answered = host_answered.clone();
    platform::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut buf = [0u8; 4096];
            let Ok(n) = socket.read(&mut buf).await else {
                continue;
            };
            let text = String::from_utf8_lossy(&buf[..n]);
            let path = text.split_whitespace().nth(1).unwrap_or_default();
            let location = json!({"directory": "/repo"});
            let body = match path.split('?').next().unwrap_or_default() {
                "/api/meta" => {
                    answered.store(true, SeqCst);
                    json!({"localRequest": false, "serversUsable": false,
                           "secretEntryAllowed": false, "capabilities": []})
                }
                "/api/storage/config/ui" => json!({"settings": {"locale": "en"}}),
                "/api/storage/state/ui" | "/api/storage/config/server" => json!({}),
                "/api/workspaces/owned/websearch-settings" => {
                    json!({"location": location, "effective": null, "scopes": []})
                }
                "/workspaces/owned/instance/api/integration" => {
                    json!({"location": location, "data": [{"id": "exa", "name": "Exa",
                           "methods": [{"type": "key"}], "connections": []}]})
                }
                "/workspaces/owned/instance/api/websearch/provider" => {
                    json!({"location": location, "data": [{"id": "exa", "name": "Exa"}]})
                }
                _ => json!({"location": location, "data": []}),
            }
            .to_string();
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = socket.write_all(reply.as_bytes()).await;
        }
    });
    let backend = Backend::unauthenticated(&base).unwrap();

    let mut rt = inline_runtime((1000.0, 2200.0));
    rt.state
        .settings
        .shared
        .borrow_mut()
        .bind(Some(backend.clone()));
    rt.update(|s, _| open_section(s, Section::Providers));
    rt.state.settings.shared.borrow_mut().provider_target =
        Some(Target::fixture(backend, "owned", None));
    let step = |rt: &mut rune::Runtime<State>| {
        rt.update(|s, tx| {
            let mut prefs = s.settings.shared.borrow_mut();
            let _ = prefs.poll();
            let _ = s.settings.web.poll(&mut prefs, &s.wake, true);
            let _ = s
                .settings
                .web
                .poll_stats(&mut prefs, &s.wake, true, 0.0, tx);
        });
        rt.frame(0.02);
        std::thread::sleep(Duration::from_millis(15));
    };

    // The second disclosure of the page is Web search.
    step(&mut rt);
    let [x, y, w, h] = rt
        .elements()
        .into_iter()
        .filter(|element| element.key.as_deref() == Some("trigger"))
        .nth(1)
        .expect("Web search disclosure")
        .rect;
    rt.pointer_down(x + w * 0.5, y + h * 0.5);
    rt.pointer_up(x + w * 0.5, y + h * 0.5);
    rt.frame(1.0);

    for _ in 0..200 {
        step(&mut rt);
        if rt.find("websearch-api-key").is_some() {
            break;
        }
        if host_answered.load(SeqCst) && rt.find("websearch-connect-open").is_some() {
            click_key(&mut rt, "websearch-connect-open");
        }
    }
    // Later polls keep it open.
    for _ in 0..5 {
        step(&mut rt);
    }
    assert!(host_answered.load(SeqCst));
    assert!(rt.find("websearch-api-key").is_some());
}
