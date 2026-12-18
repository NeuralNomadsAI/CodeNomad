use super::super::activate_notice;
use super::{Record, RecordAction, time};
use crate::{State, strings::t};
use rune::{El, Tx};
use rune_theme_codenomad::{
    layout,
    shell::notices as theme,
    window_control::{CloseKind, close_button},
};

pub(crate) fn entry(s: &State, touch: bool, skip_tab: bool) -> El {
    entry_with(s, touch, skip_tab, false)
}

pub(crate) fn direct_entry(s: &State, touch: bool, skip_tab: bool) -> El {
    entry_with(s, touch, skip_tab, true)
}

pub(crate) fn sync_touch(s: &State, touch: bool) {
    s.notifications.in_app.touch.set(touch);
}

pub(crate) fn unread_badge(s: &State) -> Option<(String, String)> {
    let unread = s.notifications.in_app.unread();
    (unread > 0).then(|| {
        (
            if unread > 9 {
                "9+".into()
            } else {
                unread.to_string()
            },
            t("toastHistory.unread").replace("{count}", &unread.to_string()),
        )
    })
}

fn entry_with(s: &State, touch: bool, skip_tab: bool, compact: bool) -> El {
    let inbox = &s.notifications.in_app;
    sync_touch(s, touch);
    let count = unread_badge(s);
    let on_press = |s: &mut State, tx: &mut Tx| {
        crate::shell::Panels::dismiss_outside(s, tx);
        if s.notifications.in_app.opened {
            close(s, tx);
        } else {
            s.notifications.in_app.pause_bubbles(tx.clock());
            s.notifications.in_app.sync_wake(tx);
            tx.focus_when_shown("notification-history-close", tx.focus_visible());
            tx.instant();
        }
    };
    if compact {
        theme::compact_bell(
            t("toastHistory.title"),
            count,
            inbox.opened,
            touch,
            skip_tab,
            on_press,
        )
    } else {
        theme::bell(
            t("toastHistory.title"),
            count,
            inbox.opened,
            touch,
            skip_tab,
            on_press,
        )
    }
}

pub(crate) fn open_history(s: &mut State, tx: &mut Tx) {
    if !s.notifications.in_app.opened {
        s.notifications.in_app.pause_bubbles(tx.clock());
        s.notifications.in_app.sync_wake(tx);
        tx.focus_when_shown("notification-history-close", tx.focus_visible());
        tx.instant();
    }
}

pub(super) fn close(s: &mut State, tx: &mut Tx) {
    s.notifications.in_app.resume_bubbles(tx.clock());
    s.notifications.in_app.sync_wake(tx);
    let anchor = if s.workspace.is_some() && crate::shell::tab_strip_menu::is_collapsed(s) {
        crate::shell::TAB_STRIP_MENU_TRIGGER
    } else {
        theme::ANCHOR
    };
    tx.return_focus(anchor, tx.focus_visible());
    tx.instant();
}

pub(crate) fn layers(s: &State, output: &mut Vec<El>) {
    let inbox = &s.notifications.in_app;
    if !inbox.toasts.entries().is_empty() && !inbox.opened {
        output.push(theme::toast_region(
            "notification-bubbles",
            t("settings.nav.notifications"),
            inbox
                .toasts
                .entries()
                .iter()
                .rev()
                .map(|entry| bubble_card(s, &entry.options, inbox.viewport.1)),
            inbox.viewport.0,
            |s: &mut State, over, tx| {
                s.notifications.in_app.set_hovered(over, tx.clock(), tx);
            },
            |s: &mut State, inside, tx| {
                s.notifications
                    .in_app
                    .set_focused_within(inside, tx.clock(), tx);
            },
        ));
    }
    if inbox.opened {
        let unread = inbox.unread();
        let has_items = !inbox.history.is_empty();
        let unread_badge = (unread > 0).then(|| {
            (
                unread.to_string(),
                t("toastHistory.unread").replace("{count}", &unread.to_string()),
            )
        });
        let actions_toolbar = Some(theme::actions_toolbar(
            has_items,
            unread > 0,
            t("toastHistory.markAllRead"),
            t("toastHistory.clearAll"),
            t("toastHistory.viewSettings"),
            |s: &mut State, tx| {
                s.notifications
                    .in_app
                    .history
                    .iter_mut()
                    .for_each(|(_, read)| *read = true);
                s.notifications.sync_badge();
                tx.instant();
            },
            |s: &mut State, tx| {
                s.notifications.in_app.history.clear();
                s.notifications.sync_badge();
                s.notifications.in_app.filter = theme::Filter::All;
                tx.instant();
            },
            |s: &mut State, tx| {
                s.notifications.in_app.resume_bubbles(tx.clock());
                s.notifications.in_app.sync_wake(tx);
                tx.instant();
                crate::settings::open_notifications(s);
            },
        ));
        let filter_toolbar = has_items.then(|| {
            let labels = theme::Filter::ALL.map(|filter| (filter, t(filter.label_key())));
            theme::filter_bar(
                t("toastHistory.filter.label"),
                inbox.filter,
                labels,
                |s: &mut State, filter, tx| {
                    s.notifications.in_app.filter = filter;
                    tx.instant();
                },
            )
        });

        let body_items = if !has_items {
            vec![theme::empty_state(
                t("toastHistory.empty"),
                "notification-history-empty",
            )]
        } else {
            let now_ms = inbox.now_ms();
            let reveal_delete = inbox.touch.get() || theme::is_mobile_viewport(inbox.viewport.0);
            let mut groups: Vec<(theme::DateGroup, Vec<El>)> = Vec::new();
            for (record, read) in inbox
                .history
                .iter()
                .filter(|(record, _)| inbox.filter.matches(record.variant))
            {
                let (group, time) = time::classify_and_format(record.created_at_ms, now_ms);
                let item_el = history_card(s, record, *read, &time, reveal_delete);
                if let Some((current, items)) = groups.last_mut()
                    && *current == group
                {
                    items.push(item_el);
                } else {
                    groups.push((group, vec![item_el]));
                }
            }
            if groups.is_empty() {
                vec![theme::empty_state(
                    t("toastHistory.empty.filter"),
                    "notification-history-empty-filter",
                )]
            } else {
                let mut seen = [0usize; 3];
                groups
                    .into_iter()
                    .map(|(group, items)| {
                        let slot = match group {
                            theme::DateGroup::Today => 0,
                            theme::DateGroup::Yesterday => 1,
                            theme::DateGroup::Earlier => 2,
                        };
                        let occurrence = seen[slot];
                        seen[slot] += 1;
                        theme::group_section(group, occurrence, t(group.label_key()), items)
                    })
                    .collect()
            }
        };

        output.push(theme::history(
            theme::HistoryChrome {
                title: t("toastHistory.title"),
                unread_badge,
                close_control: close_button(CloseKind::Window, t("toastHistory.close"), close)
                    .key("notification-history-close"),
                actions_toolbar,
                filter_toolbar,
            },
            body_items,
            inbox.viewport,
            close,
        ));
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn update_action_label(s: &State, version: &str) -> &'static str {
    if s.desktop_updates.installable_offer(version).is_some() {
        t("releases.desktop.install")
    } else {
        t("releases.upgradeRequired.action.getUpdate")
    }
}

pub(in crate::shell::notifications) fn invoke_update(
    s: &mut State,
    id: Option<u64>,
    action: &RecordAction,
    tx: &mut Tx,
) {
    if s.notifications.in_app.opened {
        close(s, tx);
    }
    if let Some(id) = id {
        s.notifications.in_app.read(id);
        s.notifications.sync_badge();
        s.notifications.in_app.dismiss_record(id, tx.clock(), tx);
    }
    let url: &str = match action {
        RecordAction::OpenUpdate { url } => {
            #[cfg(not(target_arch = "wasm32"))]
            {
                crate::launcher::desktop_updates::check_announced(s, url.clone(), tx);
                return;
            }
            #[cfg(target_arch = "wasm32")]
            url
        }
        #[cfg(not(target_arch = "wasm32"))]
        RecordAction::InstallUpdate { version } => {
            if crate::launcher::start_desktop_update_install_for_version(s, version, tx) {
                return;
            }
            let Some(url) = crate::launcher::desktop_updates::remote_release_url(s, version) else {
                crate::launcher::desktop_updates::trigger_check(s, tx);
                return;
            };
            url
        }
        #[cfg(not(target_arch = "wasm32"))]
        RecordAction::ReleasePage { url } => url,
        #[cfg(not(target_arch = "wasm32"))]
        RecordAction::DownloadApk { version } => {
            crate::launcher::desktop_updates::open_apk(s, version, tx);
            return;
        }
    };
    #[cfg(not(target_arch = "wasm32"))]
    let fallback = url.to_owned();
    let _ = tx.open_url_then(url, move |s: &mut State, result, tx| {
        if result.is_err() {
            #[cfg(not(target_arch = "wasm32"))]
            {
                super::super::desktop_notice(s, super::super::DesktopNotice::Failed(fallback));
                tx.instant();
            }
            #[cfg(target_arch = "wasm32")]
            crate::settings::open_preferences(s);
        }
        let _ = tx;
    });
}

fn release_action(
    _s: &State,
    action: &RecordAction,
    id: u64,
) -> theme::HistoryAction<'static, State> {
    let label = match action {
        RecordAction::OpenUpdate { .. } => {
            if cfg!(target_arch = "wasm32") {
                t("releases.devUpdateAvailable.action")
            } else {
                t("releases.upgradeRequired.action.getUpdate")
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        RecordAction::ReleasePage { .. } => t("releases.upgradeRequired.action.getUpdate"),
        #[cfg(not(target_arch = "wasm32"))]
        RecordAction::DownloadApk { .. } => t("settings.info.updates.downloadApk"),
        #[cfg(not(target_arch = "wasm32"))]
        RecordAction::InstallUpdate { version } => update_action_label(_s, version),
    };
    let action = action.clone();
    theme::HistoryAction {
        label,
        invoke: Box::new(move |s, tx| invoke_update(s, Some(id), &action, tx)),
    }
}

fn history_card(s: &State, record: &Record, read: bool, time: &str, reveal_delete: bool) -> El {
    let id = record.id;
    let read_label = if read {
        record.title.clone()
    } else {
        format!(
            "{} · {}",
            record.title,
            t("toastHistory.unread").replace("{count}", "1")
        )
    };
    let action = match &record.action {
        Some(action) => Some(release_action(s, action, id)),
        None => record
            .target
            .clone()
            .filter(|target| crate::workspace::owns_notification(s, target))
            .map(|target| {
                let label = if target.session.is_empty() {
                    "folderSelection.recent.switchToOpenProject"
                } else {
                    "interruption.viewConversation"
                };
                theme::HistoryAction {
                    label: t(label),
                    invoke: Box::new(move |s: &mut State, tx: &mut Tx| {
                        if s.notifications.in_app.opened {
                            close(s, tx);
                        }
                        s.notifications.in_app.read(id);
                        s.notifications.sync_badge();
                        s.notifications.in_app.dismiss_record(id, tx.clock(), tx);
                        activate_notice(s, target.clone());
                    }),
                }
            }),
    };
    theme::history_item(
        theme::HistoryItem {
            id,
            variant: record.variant,
            title: &record.title,
            body: &record.body,
            time,
            read,
            reveal_delete,
            read_label: &read_label,
            delete_label: t("toastHistory.deleteItem"),
        },
        action,
        move |s: &mut State, tx| {
            s.notifications.in_app.read(id);
            s.notifications.sync_badge();
            tx.instant();
        },
        move |s: &mut State, tx| {
            s.notifications
                .in_app
                .history
                .retain(|(record, _)| record.id != id);
            s.notifications.sync_badge();
            tx.instant();
        },
    )
}

fn bubble_card(s: &State, record: &Record, height: f32) -> El {
    let skip_tab = s.shell.has_floating();
    let id = record.id;
    let mut toolbar = layout::action_row();
    if let Some(action) = &record.action {
        let action = release_action(s, action, id);
        toolbar = toolbar.child(
            layout::button_tx(action.label, false, action.invoke).tab_index(if skip_tab {
                -1
            } else {
                0
            }),
        );
    } else if let Some(target) = record
        .target
        .clone()
        .filter(|target| crate::workspace::owns_notification(s, target))
    {
        let label = if target.session.is_empty() {
            "folderSelection.recent.switchToOpenProject"
        } else {
            "interruption.viewConversation"
        };
        toolbar = toolbar.child(
            layout::button_tx(t(label), false, move |s: &mut State, tx| {
                s.notifications.in_app.read(id);
                s.notifications.sync_badge();
                s.notifications.in_app.dismiss_record(id, tx.clock(), tx);
                activate_notice(s, target.clone());
            })
            .tab_index(if skip_tab { -1 } else { 0 }),
        );
    }
    toolbar = toolbar.child(
        layout::button_tx(t("toastHistory.close"), false, move |s: &mut State, tx| {
            s.notifications.in_app.dismiss_record(id, tx.clock(), tx);
        })
        .tab_index(if skip_tab { -1 } else { 0 })
        .key(format!("notification-dismiss-{id}")),
    );
    theme::toast(
        theme::ToastCard {
            key: format!("notification-{id}"),
            variant: record.variant,
            title: &record.title,
            body: &record.body,
            toolbar,
            bubble_height: Some(height),
            skip_tab,
        },
        move |s: &mut State, tx| {
            s.notifications.in_app.dismiss_record(id, tx.clock(), tx);
        },
    )
}
