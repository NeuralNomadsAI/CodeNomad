use super::*;
use crate::settings::{
    opencode::remote::{ServerPicker, ServersSupport, Target},
    responsive::Section,
};
use serde_json::json;
use std::time::Instant;

const PROOF: &str =
    "X-CodeNomad-Backend-Authority: AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\r\n";

async fn pump_saved(rt: &mut Runtime<Harness>, label: &str, until: impl Fn(&Harness) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        rt.update(|s, _| {
            let prefs = s.shared.borrow();
            s.remote
                .poll_bridges(&prefs, ServersSupport::Usable, &s.wake);
        });
        rt.frame(0.02);
        if until(&rt.state) {
            rt.frame(1.0);
            return;
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    panic!("condition '{label}' did not settle in time");
}

fn telegram_status(pairing: bool, chats: Value) -> Value {
    json!({
        "configured": true,
        "enabled": true,
        "running": true,
        "botId": 123456789,
        "botUsername": "synthetic_bot",
        "maskedToken": "123456789:***",
        "autoMirrorNewThreads": false,
        "defaultChatId": null,
        "activePairing": pairing
            .then(|| json!({"expiresAt": 4102444800000u64, "remainingAttempts": 10})),
        "pairedChats": chats,
        "bindings": []
    })
}

#[test]
fn a_saved_server_shows_its_bridges_and_notices_a_redeemed_code() {
    platform::block_on(async {
        let telegram = Arc::new(Mutex::new(telegram_status(false, json!([]))));
        let state = telegram.clone();
        let server = MockServer::start_with_headers(PROOF, move |method, path, _| {
            let relayed = path.strip_prefix("/api/backends/studio");
            let value = match (method.as_str(), relayed.unwrap_or(&path)) {
                (_, "/api/telegram/status" | "/api/discord/status" | "/api/slack/status")
                    if relayed.is_none() =>
                {
                    None
                }
                ("GET", "/api/meta") => Some(json!({
                    "apiContract": 1,
                    "serverId": if relayed.is_some() { "srv-studio" } else { "srv-host" },
                    "capabilities": []
                })),
                ("GET", "/api/remote-control/status") => Some(json!({"manageable": false})),
                ("GET", "/api/telegram/status") => Some(state.lock().unwrap().clone()),
                ("GET", "/api/discord/status") => Some(json!({
                    "configured": false, "enabled": false, "running": false,
                    "autoMirrorNewThreads": false, "pairedChannels": [], "bindings": []
                })),
                ("GET", "/api/slack/status") => Some(json!({
                    "configured": false, "enabled": false, "running": false,
                    "autoMirrorNewThreads": false, "pairedChannels": [], "bindings": []
                })),
                ("GET", "/api/direct/threads") => Some(json!({"threads": []})),
                ("POST", "/api/telegram/pairing") if relayed.is_some() => {
                    let next = telegram_status(true, json!([]));
                    *state.lock().unwrap() = next.clone();
                    Some(json!({
                        "code": "CN-SYNTH-00001", "expiresAt": 4102444800000u64, "status": next
                    }))
                }
                _ => None,
            };
            std::future::ready(match value {
                Some(value) => (200, "application/json", value.to_string()),
                None => (404, "application/json", "{}".into()),
            })
        })
        .await;

        let mut rt = chat_runtime(&server.base);
        rt.update(|s, _| {
            let mut prefs = s.shared.borrow_mut();
            prefs.fixture_config_doc(json!({"settings": {"locale": "en", "multiBackend": true}}));
            prefs.fixture_state(json!({"remoteServers": [{
                "id": "studio", "name": "Studio",
                "baseUrl": "https://studio.example:9898", "skipTlsVerify": false
            }]}));
        });
        pump_saved(&mut rt, "host has no bridges", |s| {
            s.remote.telegram.is_hidden()
        })
        .await;
        rt.update(|s, _| {
            let prefs = s.shared.borrow();
            s.remote
                .server
                .preselect(&prefs, Target::Remote("studio".into()));
        });
        pump_saved(&mut rt, "saved server bridges", |s| {
            s.remote.telegram.status_loaded()
                && s.remote.discord.status_loaded()
                && s.remote.slack.status_loaded()
        })
        .await;
        for bridge in ["telegram", "discord", "slack"] {
            assert!(
                rt.find(&format!("remote-{bridge}-disclosure")).is_some(),
                "{bridge} card"
            );
        }

        click(&mut rt, "remote-telegram-pair-create");
        pump_saved(&mut rt, "code issued by the saved server", |s| {
            s.remote.telegram.pairing_code_for_test() == Some("CN-SYNTH-00001")
        })
        .await;

        // The user sends the code in Telegram: no event reaches this window.
        *telegram.lock().unwrap() = telegram_status(
            false,
            json!([{
                "chatId": 99001, "chatType": "private", "title": "Synthetic User",
                "username": "synth_user", "pairedByUserId": 99001,
                "pairedAt": 1700000000000u64
            }]),
        );
        pump_saved(&mut rt, "redeemed code noticed", |s| {
            s.remote.telegram.status_loaded() && s.remote.telegram.pairing_code_for_test().is_none()
        })
        .await;
    });
}

#[test]
fn bridges_recover_from_a_failed_read_when_the_connection_is_verified_again() {
    platform::block_on(async {
        #[derive(Clone, Copy, PartialEq)]
        enum Phase {
            Failing,
            Dropped,
            Back,
        }
        let phase = Arc::new(Mutex::new(Phase::Failing));
        let state = phase.clone();
        let server = MockServer::start(move |method, path, _| {
            let phase = *state.lock().unwrap();
            let bridge = path.ends_with("/status") && path != "/api/remote-control/status";
            let (code, body) = match (method, path) {
                ("GET", "/api/meta") if phase == Phase::Dropped => (200, json!({})),
                ("GET", "/api/meta") => (
                    200,
                    json!({"serverId": "host", "apiContract": 1, "capabilities": []}),
                ),
                ("GET", "/api/remote-control/status") => (200, json!({"manageable": false})),
                ("GET", "/api/telegram/status") if phase == Phase::Back => {
                    (200, telegram_status(false, json!([])))
                }
                ("GET", _) if bridge && phase == Phase::Back => (
                    200,
                    json!({
                        "configured": false, "enabled": false, "running": false,
                        "autoMirrorNewThreads": false, "pairedChannels": [], "bindings": []
                    }),
                ),
                ("GET", _) if bridge => (503, json!({})),
                ("GET", "/api/direct/threads") => (200, json!({"threads": []})),
                _ => (404, json!({})),
            };
            (code, "application/json", body.to_string())
        })
        .await;
        let mut rt = chat_runtime(&server.base);
        let backend = rt.state.shared.borrow().backend.clone().unwrap();
        backend.attest_server().await.unwrap();
        pump_saved(&mut rt, "bridge reads failed", |s| {
            s.remote.telegram.visible_error().is_some()
                && s.remote.discord.visible_error().is_some()
                && s.remote.slack.visible_error().is_some()
        })
        .await;

        *phase.lock().unwrap() = Phase::Dropped;
        let before = backend.client.drop_generation();
        assert!(backend.server_id().await.is_err());
        assert_ne!(before, backend.client.drop_generation());
        pump_saved(&mut rt, "bridges wait for the connection", |s| {
            !s.remote.telegram.busy() && !s.remote.discord.busy() && !s.remote.slack.busy()
        })
        .await;
        *phase.lock().unwrap() = Phase::Back;
        backend.attest_server().await.unwrap();
        pump_saved(&mut rt, "bridges loaded again", |s| {
            s.remote.telegram.status_loaded()
                && s.remote.discord.status_loaded()
                && s.remote.slack.status_loaded()
        })
        .await;
    });
}

#[test]
fn a_server_that_stops_confirming_itself_is_not_asked_forever() {
    platform::block_on(async {
        let failing = Arc::new(Mutex::new(false));
        let state = failing.clone();
        let server = MockServer::start(move |method, path, _| {
            let (code, body) = match (method, path) {
                ("GET", "/api/meta") if *state.lock().unwrap() => (503, json!({})),
                ("GET", "/api/meta") => (
                    200,
                    json!({"serverId": "host", "apiContract": 1, "capabilities": []}),
                ),
                ("GET", "/api/remote-control/status") => (200, json!({"manageable": false})),
                _ => (404, json!({})),
            };
            (code, "application/json", body.to_string())
        })
        .await;
        let mut rt = chat_runtime(&server.base);
        let backend = rt.state.shared.borrow().backend.clone().unwrap();
        backend.attest_server().await.unwrap();
        *failing.lock().unwrap() = true;
        pump_saved(&mut rt, "bridge reads failed", |s| {
            s.remote.telegram.visible_error().is_some()
                && s.remote.discord.visible_error().is_some()
                && s.remote.slack.visible_error().is_some()
        })
        .await;
        for _ in 0..10 {
            pump_saved(&mut rt, "bridges stay idle", |s| {
                assert!(!s.remote.telegram.busy());
                assert!(!s.remote.discord.busy() && !s.remote.slack.busy());
                true
            })
            .await;
        }
    });
}

#[test]
fn a_paired_browser_manages_bridges() {
    platform::block_on(async {
        let server = MockServer::start(|method, path, _| {
            let body = match (method, path) {
                ("GET", "/api/meta") => json!({
                    "serverId": "tunnel-host", "apiContract": 1, "localRequest": false,
                    "capabilities": ["remote-control", "device-approval"]
                }),
                ("GET", "/api/telegram/status") => telegram_status(false, json!([])),
                ("POST", "/api/telegram/pairing") => json!({
                    "code": "CN-SYNTH-00002", "expiresAt": 4102444800000u64,
                    "status": telegram_status(true, json!([]))
                }),
                ("GET", "/api/direct/threads") => json!({"threads": []}),
                _ => json!({}),
            };
            (200, "application/json", body.to_string())
        })
        .await;
        let backend = Backend::unauthenticated(&server.base).unwrap();
        backend.attest_server().await.unwrap();
        let mut rt = crate::settings::web_tests::inline_runtime((1150.0, 2400.0));
        rt.update(|s, _| {
            let mut prefs = s.settings.shared.borrow_mut();
            prefs.bind(Some(backend));
            prefs.main_wake = Some(s.wake.clone());
            drop(prefs);
            let chat = crate::settings::responsive::Section::Conversation;
            crate::settings::web::open_section(s, chat);
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut clicked = false;
        while rt
            .state
            .settings
            .web
            .remote
            .telegram
            .pairing_code_for_test()
            != Some("CN-SYNTH-00002")
        {
            assert!(
                Instant::now() < deadline,
                "bridge unusable, clicked: {clicked}"
            );
            rt.update(|s, _| {
                let mut prefs = s.settings.shared.borrow_mut();
                prefs.poll();
                s.settings.web.poll(&mut prefs, &s.wake, true);
            });
            rt.frame(0.02);
            if !clicked && rt.find("remote-telegram-pair-create").is_some() {
                rt.frame(1.0);
                click(&mut rt, "remote-telegram-pair-create");
                clicked = true;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });
}

async fn pump_cards(rt: &mut Runtime<Harness>, label: &str, until: impl Fn(&Harness) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        rt.update(|s, _| {
            let prefs = s.shared.borrow();
            let support = ServersSupport::Usable;
            s.remote.poll_with_servers(&prefs, support, &s.wake);
            s.remote.poll_bridges(&prefs, support, &s.wake);
        });
        rt.frame(0.02);
        if until(&rt.state) {
            rt.frame(1.0);
            return;
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    panic!("condition '{label}' did not settle in time");
}

fn choose(rt: &mut Runtime<Harness>, target: Target) {
    rt.update(|s, _| s.remote.choose(&mut s.shared.borrow_mut(), target));
}

fn cards_loaded(s: &Harness) -> bool {
    s.remote.snapshot_verified && s.remote.direct.meta_loaded() && s.remote.telegram.status_loaded()
}

#[test]
fn an_unconfirmed_write_is_held_until_its_own_server_is_read() {
    platform::block_on(async {
        // While down, Studio answers writes with nothing usable and fails every read.
        let down = Arc::new(Mutex::new(false));
        let studio_down = down.clone();
        let server = MockServer::start_with_headers(PROOF, move |method, path, _| {
            let path = path.split('?').next().unwrap_or_default();
            let relayed = path.strip_prefix("/api/backends/studio");
            let studio = relayed.is_some();
            let lost = studio && *studio_down.lock().unwrap();
            let value = match (method.as_str(), relayed.unwrap_or(path)) {
                (_, "/api/meta") => Some(json!({
                    "apiContract": 1, "serverId": if studio { "srv-studio" } else { "srv-host" },
                    "capabilities": [], "localRequest": true, "listeningMode": "all"
                })),
                ("GET", _) if lost => None,
                ("GET", "/api/auth/status") => Some(json!({"authenticated": true})),
                ("GET", "/api/storage/config/server") => Some(json!({"listeningMode": "all"})),
                ("GET", "/api/remote-control/status") => Some(json!({"manageable": true})),
                ("GET", "/api/remote-control/devices") => Some(json!({"devices": []})),
                ("GET", "/api/telegram/status") => Some(telegram_status(false, json!([]))),
                ("GET", "/api/direct/threads") => Some(json!({"threads": []})),
                _ => None,
            };
            std::future::ready(match value {
                Some(value) => (200, "application/json", value.to_string()),
                None if lost => (200, "application/json", "lost".into()),
                None => (404, "application/json", "{}".into()),
            })
        })
        .await;

        let mut rt = new_runtime(&server.base);
        rt.update(|s, _| {
            let mut prefs = s.shared.borrow_mut();
            prefs.fixture_config_doc(json!({"settings": {"locale": "en", "multiBackend": true}}));
            prefs.fixture_state(json!({"remoteServers": [{
                "id": "studio", "name": "Studio",
                "baseUrl": "https://studio.example:9898", "skipTlsVerify": false
            }]}));
        });
        choose(&mut rt, Target::Remote("studio".into()));
        pump_cards(&mut rt, "Studio read", cards_loaded).await;
        *down.lock().unwrap() = true;

        if rt.find("remote-https-port").is_none() {
            click(&mut rt, "trigger");
        }
        click(&mut rt, "remote-https-port");
        rt.paste("10443");
        rt.frame(0.02);
        click(&mut rt, "remote-https-port-save");
        pump_cards(&mut rt, "direct access write lost", |s| {
            s.remote.direct.mode_idle() && s.remote.direct.has_unresolved_write()
        })
        .await;

        rt.update(|s, _| {
            let prefs = s.shared.borrow();
            let studio = s.remote.active_backend(&prefs).cloned().unwrap();
            s.remote
                .start(&prefs, &studio, &s.wake, Action::SetPreviews(true));
        });
        pump_cards(&mut rt, "tunnel write lost", |s| {
            s.remote.flight.is_none() && s.remote.unconfirmed.is_some()
        })
        .await;

        rt.update(|s, _| s.chat = true);
        rt.frame(1.0);
        click(&mut rt, "remote-telegram-pair-create");
        pump_cards(&mut rt, "bridge write lost", |s| {
            !s.remote.telegram.busy() && s.remote.telegram.has_unresolved_write()
        })
        .await;
        rt.update(|s, _| s.chat = false);

        choose(&mut rt, Target::Local);
        assert!(rt.state.remote.server.is_local());
        pump_cards(&mut rt, "host read", cards_loaded).await;
        assert!(!rt.state.remote.left_unconfirmed.is_empty(), "tunnel");
        assert!(
            rt.state.remote.direct.has_unresolved_write(),
            "direct access"
        );
        assert!(rt.state.remote.telegram.has_unresolved_write(), "bridge");

        *down.lock().unwrap() = false;
        choose(&mut rt, Target::Remote("studio".into()));
        pump_cards(&mut rt, "Studio read again", |s| {
            !s.remote.has_unresolved_write()
        })
        .await;
    });
}

/// Records Settings as opened from a tab of `server`, as `tab_server::opened` does.
fn open_from_tab(s: &mut crate::State, section: Section, tab: &str, server: Target) {
    crate::settings::web::open_section(s, section);
    let mut prefs = s.settings.shared.borrow_mut();
    prefs.server_choices.opened_from(Some(tab.into()), server);
}

async fn inline_wait(rt: &mut Runtime<crate::State>, host: &Backend, key: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        rt.update(|s, _| {
            let mut prefs = s.settings.shared.borrow_mut();
            prefs.poll();
            // The host's own requests are watched whatever server Settings shows.
            prefs.device_approval.poll(Some(host), None, true, &s.wake);
            s.settings.web.poll(&mut prefs, &s.wake, true);
        });
        rt.frame(0.02);
        if rt.find(key).is_some() {
            rt.frame(1.0);
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("expected {key}");
}

#[test]
fn inline_settings_of_a_saved_server_tab_never_act_on_the_host() {
    platform::block_on(async {
        let reachable = Arc::new(Mutex::new(false));
        let up = reachable.clone();
        let server = MockServer::start_with_headers(PROOF, move |_, path, _| {
            let path = path.split('?').next().unwrap_or_default();
            let relayed = path.strip_prefix("/api/backends/studio");
            let name = if relayed.is_some() { "studio" } else { "host" };
            let (code, body) = match relayed.unwrap_or(path) {
                "/api/meta" if relayed.is_some() && !*up.lock().unwrap() => (503, json!({})),
                "/api/meta" => (
                    200,
                    json!({
                        "serverId": name, "apiContract": 1, "localRequest": false,
                        "serversUsable": true, "capabilities": ["device-approval"]
                    }),
                ),
                "/api/storage/config/ui" => (
                    200,
                    json!({"settings": {"locale": "en", "multiBackend": true}}),
                ),
                "/api/storage/state/ui" => (
                    200,
                    json!({"remoteServers": [{
                        "id": "studio", "name": "Studio",
                        "baseUrl": "https://studio.example:9898", "skipTlsVerify": false
                    }]}),
                ),
                "/api/remote-control/status" => (200, json!({"manageable": false})),
                "/api/remote-control/device-requests" => (
                    200,
                    json!({"devices": [], "pending": {
                        "id": name, "device": "Phone", "createdAt": "2026-12-07T03:04:05Z"
                    }}),
                ),
                "/api/telegram/status" => (200, telegram_status(false, json!([]))),
                _ => (404, json!({})),
            };
            std::future::ready((code, "application/json", body.to_string()))
        })
        .await;
        let host = Backend::unauthenticated(&server.base).unwrap();
        host.attest_server().await.unwrap();
        let posted = |suffix: &str| -> Vec<String> {
            let log = server.log.lock().unwrap();
            log.iter()
                .filter(|(method, path, _)| method == "POST" && path.ends_with(suffix))
                .map(|(_, path, _)| path.clone())
                .collect()
        };
        let mut rt = crate::settings::web_tests::inline_runtime((1150.0, 2400.0));
        rt.update(|s, _| {
            let mut prefs = s.settings.shared.borrow_mut();
            prefs.bind(Some(host.clone()));
            prefs.main_wake = Some(s.wake.clone());
            drop(prefs);
            let studio = Target::Remote("studio".into());
            open_from_tab(s, Section::Remote, "studio project", studio);
        });

        inline_wait(&mut rt, &host, "opencode-remote-retry").await;
        assert!(rt.find("remote-server-trigger").is_some());
        assert!(rt.find("remote-control-refresh").is_none());
        assert!(rt.find("device-approve").is_none());

        *reachable.lock().unwrap() = true;
        click(&mut rt, "opencode-remote-retry");
        inline_wait(&mut rt, &host, "device-approval-code-studio").await;
        assert!(rt.find("device-approval-code-host").is_none());
        click(&mut rt, "device-approval-code-studio");
        rt.paste("H6P3WD");
        rt.frame(0.02);
        click(&mut rt, "device-approve");

        rt.update(|s, _| {
            let studio = Target::Remote("studio".into());
            open_from_tab(s, Section::Conversation, "studio project", studio);
        });
        inline_wait(&mut rt, &host, "remote-telegram-pair-create").await;
        click(&mut rt, "remote-telegram-pair-create");

        rt.update(|s, _| open_from_tab(s, Section::Remote, "host project", Target::Local));
        inline_wait(&mut rt, &host, "device-approval-code-host").await;
        assert!(rt.find("device-approval-code-studio").is_none());

        // Back on the saved server's tab, both sections are that server's again.
        rt.update(|s, _| {
            let studio = Target::Remote("studio".into());
            open_from_tab(s, Section::Remote, "studio project", studio);
        });
        inline_wait(&mut rt, &host, "device-approval-code-studio").await;
        assert!(rt.find("device-approval-code-host").is_none());
        rt.update(|s, _| {
            let studio = Target::Remote("studio".into());
            open_from_tab(s, Section::Conversation, "studio project", studio);
        });
        inline_wait(&mut rt, &host, "remote-telegram-pair-create").await;
        click(&mut rt, "remote-telegram-pair-create");

        for _ in 0..100 {
            if posted("/pairing").len() == 2 && !posted("/decision").is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(
            posted("/decision"),
            ["/api/backends/studio/api/remote-control/device-requests/decision"]
        );
        assert_eq!(
            posted("/pairing"),
            ["/api/backends/studio/api/telegram/pairing"; 2]
        );
    });
}
