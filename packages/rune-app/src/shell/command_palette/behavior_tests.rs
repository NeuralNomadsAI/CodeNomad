use super::{commands, execute_by_entry, targets::EntryId};
use crate::{State, files::test_http::Http, platform, settings, strings};
use rune::Tx;
use rune_theme_codenomad::catalogue::SUPPORTED_LOCALES;
use serde_json::json;
use std::time::Duration;

const IDS: [&str; 9] = [
    "thinking",
    "thinking-default-visibility",
    "diff-view-split",
    "diff-view-unified",
    "tool-output-default-visibility",
    "diagnostics-default-visibility",
    "tool-inputs-visibility",
    "token-usage-visibility",
    "auto-cleanup-blank-sessions",
];

#[test]
fn all_nine_preferences_are_localized_system_commands_with_configurable_shortcuts() {
    let mut s = crate::init();
    settings::fixture_config(&mut s, "http://127.0.0.1:9/", json!({"locale": "en"}));
    for locale in SUPPORTED_LOCALES {
        strings::with_locale(locale, || {
            let items = commands::collect(&s)
                .into_iter()
                .filter(|item| IDS.contains(&item.id))
                .collect::<Vec<_>>();
            assert_eq!(items.iter().map(|item| item.id).collect::<Vec<_>>(), IDS);
            for item in items {
                assert_eq!(item.category, commands::Category::System);
                assert!(!item.disabled);
                assert!(!item.label.starts_with("commands."), "{locale}: {item:?}");
                assert!(
                    item.description
                        .as_deref()
                        .is_some_and(|desc| !desc.starts_with("commands.")),
                    "{locale}: {item:?}"
                );
                assert_eq!(item.shortcut_id, Some(item.id));
                assert_eq!(item.shortcut(&s), None);
            }
        });
    }
}

#[test]
fn each_behavior_command_saves_its_preference_and_preserves_independent_choices() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut s = crate::init();
        let (_stream, incoming) = codenomad_client::bounded(1);
        s.incoming = Some(incoming);
        let mut saved = json!({
            "locale": "en",
            "showThinkingBlocks": false,
            "thinkingBlocksExpansion": "collapsed",
            "toolCallExpansionDefaults": {
                "preset": "custom", "thinking": "collapsed",
                "tools": {
                    "bash":"expanded", "read":"collapsed", "write":"expanded",
                    "edit":"expanded", "patch":"expanded", "webfetch":"expanded",
                    "websearch":"expanded", "glob":"expanded", "grep":"expanded",
                    "task":"expanded", "execute":"expanded", "skill":"collapsed",
                    "question":"expanded", "invalid":"collapsed", "other":"expanded"
                }
            },
            "toolOutputExpansion": "expanded",
            "usageMetricsExpansion": "expanded"
        });
        settings::fixture_config(&mut s, &http.backend.base, saved.clone());
        let mut tx = Tx::default();
        for (command, patch) in [
            (
                "thinking-default-visibility",
                json!({"thinkingBlocksExpansion":"expanded",
                    "toolCallExpansionDefaults":{"preset":"custom","thinking":"expanded"}}),
            ),
            ("thinking", json!({"showThinkingBlocks":true})),
            ("diff-view-unified", json!({"diffViewMode":"unified"})),
            ("diff-view-split", json!({"diffViewMode":"split"})),
            (
                "tool-output-default-visibility",
                json!({"toolCallExpansionDefaults":{"preset":"custom","tools":{"other":"hidden"}}}),
            ),
            (
                "diagnostics-default-visibility",
                json!({"diagnosticsExpansion":"hidden"}),
            ),
            (
                "tool-inputs-visibility",
                json!({"toolInputsVisibility":"expanded"}),
            ),
            ("token-usage-visibility", json!({"showUsageMetrics":true})),
            (
                "auto-cleanup-blank-sessions",
                json!({"autoCleanupBlankSessions":false}),
            ),
        ] {
            wait_for_command(&mut s, command, &mut tx).await;
            assert!(
                execute_by_entry(&mut s, &EntryId::Command(command), &mut tx),
                "{command}"
            );
            loop {
                let request = tokio::time::timeout(Duration::from_secs(30), async {
                    let mut accept = std::pin::pin!(http.accept());
                    loop {
                        settings::poll(&mut s, &mut tx);
                        if let Ok(request) =
                            tokio::time::timeout(Duration::from_millis(20), &mut accept).await
                        {
                            break request;
                        }
                    }
                })
                .await
                .unwrap_or_else(|_| panic!("no preferences request for {command}"));
                let line = request.header.lines().next().unwrap();
                if line == "GET /api/storage/config/ui?authoritative=1 HTTP/1.1" {
                    request.reply(200, json!({"settings": saved})).await;
                    continue;
                }
                assert_eq!(line, "PATCH /api/storage/config/ui HTTP/1.1");
                assert_eq!(request.body, json!({"settings": patch}), "{command}");
                for (key, value) in patch.as_object().unwrap() {
                    match key.as_str() {
                        "toolCallExpansionDefaults" => {
                            if let Some(thinking) = value.get("thinking") {
                                saved[key]["thinking"] = thinking.clone();
                            }
                            if let Some(other) = value.pointer("/tools/other") {
                                saved[key]["tools"]["other"] = other.clone();
                            }
                        }
                        _ => saved[key] = value.clone(),
                    }
                }
                request.reply(200, json!({"settings": saved})).await;
                break;
            }
            if command.starts_with("diff-view-") {
                use rune_theme_codenomad::git_diff::DiffMode;
                let mode = if command == "diff-view-split" {
                    DiffMode::Split
                } else {
                    DiffMode::Unified
                };
                wait_for_command(&mut s, command, &mut tx).await;
                assert_eq!(s.tool_diff_preferences.effective_mode(false), mode);
            }
        }
        wait_for_command(&mut s, "auto-cleanup-blank-sessions", &mut tx).await;
        assert_eq!(
            strings::with_locale("en", || commands::collect(&s))
                .into_iter()
                .find(|item| item.id == "auto-cleanup-blank-sessions")
                .unwrap()
                .label,
            "Auto-Cleanup Blank Sessions · Disabled"
        );
    });
}

async fn wait_for_command(s: &mut State, command: &str, tx: &mut Tx) {
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            settings::poll(s, tx);
            if commands::collect(s)
                .iter()
                .any(|item| item.id == command && !item.disabled)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("command stayed disabled: {command}"));
}
