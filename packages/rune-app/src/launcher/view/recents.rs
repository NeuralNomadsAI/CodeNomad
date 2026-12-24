use super::{recent_menu, remote, source_action, sources};
use crate::{
    State,
    launcher::{self, recent},
    screen,
    strings::t,
    workspace,
};
use codenomad_client::settings::servers::RemoteServerProfile;
use rune::{El, col};
use rune_theme_codenomad::{
    Space, launcher as theme,
    layout::{self, Layout},
    search_field::SearchField,
};
use std::rc::Rc;

pub(super) struct RecentCard<'a> {
    pub(super) scope: &'a Rc<()>,
    pub(super) waiting: bool,
    pub(super) busy: bool,
    pub(super) switch_blocked: bool,
    pub(super) saved_servers: &'a [RemoteServerProfile],
    pub(super) server_phones: &'a [launcher::device_tabs::Device],
    pub(super) phones: &'a [launcher::device_tabs::Device],
    pub(super) shown: &'a [String],
    pub(super) selected_device: Option<&'a launcher::device_tabs::Device>,
    pub(super) browse_folder_label: &'a str,
    pub(super) browse_folder_help: &'a str,
}

fn recent_filter_bar(l: &launcher::Launcher, scope: &Rc<()>) -> El {
    SearchField::row(
        layout::hinted_field(&l.recent_query, t("newInstanceLauncher.searchPlaceholder"))
            .label(t("newInstanceLauncher.searchLabel"))
            .input_mode(rune::InputMode::Search)
            .autofill(rune::Autofill::Off)
            .on_edit({
                let scope = Rc::clone(scope);
                move |s: &mut State| {
                    if s.current_scope(&scope)
                        && let Some(l) = s.screen.launcher_mut()
                    {
                        &mut l.recent_query
                    } else {
                        &mut s.rejected_edit
                    }
                }
            })
            .on_key({
                let scope = Rc::clone(scope);
                move |s: &mut State, event, tx| {
                    if event.key == rune::Key::Escape
                        && event.mods == rune::Mods::default()
                        && s.current_scope(&scope)
                        && let Some(l) = s.screen.launcher_mut()
                        && !l.recent_query.text.is_empty()
                    {
                        if !tx.key_repeat() {
                            l.recent_query = rune::TextEdit::new("");
                            tx.focus("recent-filter", tx.focus_visible());
                        }
                        return true;
                    }
                    false
                }
            }),
        "recent-filter",
    )
    .clear_button(
        !l.recent_query.text.is_empty(),
        t("sessionList.status.clear"),
        screen::action_tx(scope, |s, tx| {
            if let Some(l) = s.screen.launcher_mut() {
                l.recent_query = rune::TextEdit::new("");
            }
            tx.focus("recent-filter", tx.focus_visible());
        }),
    )
    .bottom_border(rune_theme_codenomad::search_field::SearchBorder::Row)
    .build()
}

fn recent_list(
    s: &State,
    l: &launcher::Launcher,
    props: &RecentCard<'_>,
    recents: &[recent::RecentEntry],
    source_prefix: &str,
    recent_disabled: bool,
) -> El {
    let remote = l.saved_server.as_ref();
    let now_ms = recent::now_epoch_ms();
    let mut list = col().full_width().role("list");
    let sidecar_content_allowed = launcher::remote_sidecars::content_allowed(s);
    for entry in recents {
        let primary_key = entry.row_key();
        // A saved destination reached from Home checks its own catalogue after connecting.
        let (needs_catalog, profile_id) = match &entry.kind {
            recent::RecentKind::Folder => (false, None),
            recent::RecentKind::SideCar(_) => (true, None),
            recent::RecentKind::Device(target) if !target.profile.is_empty() => {
                (target.sidecar && remote.is_some(), Some(&target.profile))
            }
            recent::RecentKind::Device(target) => (target.sidecar, None),
        };
        let destination = profile_id
            .and_then(|id| props.saved_servers.iter().find(|p| &p.id == id))
            .cloned();
        let open_disabled = recent_disabled
            || (profile_id.is_some() && destination.is_none())
            || (needs_catalog && !sidecar_content_allowed);
        let can_open = move |s: &State| {
            destination
                .as_ref()
                .is_none_or(|profile| sources::still_saved(s, profile))
                && (!needs_catalog || launcher::remote_sidecars::content_allowed(s))
        };
        let rel = entry
            .last_accessed
            .map(|ts| recent::format_relative_time(ts, now_ms));
        let open_badge = entry.open_tab_key.as_ref().map(|tab_key| {
            let target = tab_key.clone();
            let can_open = can_open.clone();
            let badge_a11y = format!(
                "{} · {}",
                t("folderSelection.recent.switchToOpenProject"),
                entry.display_name
            );
            theme::open_badge_button(
                &entry.open_badge_key(),
                t("folderSelection.recent.openBadge"),
                &badge_a11y,
                t("folderSelection.recent.switchToOpenProject"),
                open_disabled,
                source_action(props.scope, l, move |s, tx| {
                    if can_open(s) {
                        workspace::select(s, &target, tx);
                    }
                }),
            )
        });
        let open_elsewhere = entry
            .open_elsewhere
            .then(|| t("folderSelection.recent.openElsewhere"));
        let (trigger, _popover) = recent_menu::build_recent_menu(s, entry, recent_disabled);
        let row = match &entry.kind {
            recent::RecentKind::Device(target) => {
                let label = format!(
                    "{} · {} · {}",
                    entry.display_name, target.source, entry.display_path
                );
                let prefix = format!("{} ·", target.source);
                let glyph = if target.sidecar {
                    &theme::SIDECAR
                } else if target.profile.is_empty() {
                    &theme::FOLDER
                } else {
                    &theme::SERVER
                };
                let target = target.clone();
                theme::recent_row(
                    theme::RecentRow {
                        key: &primary_key,
                        glyph,
                        display_name: &entry.display_name,
                        source_prefix: Some(&prefix),
                        display_path: &entry.display_path,
                        literal_subtitle: !target.sidecar,
                        relative_time: rel.as_deref(),
                        open_badge,
                        open_elsewhere,
                        a11y_label: &label,
                        disabled: open_disabled,
                    },
                    Some(trigger),
                    source_action(props.scope, l, move |s, tx| {
                        if can_open(s) {
                            launcher::remote_sidecars::open_device(s, target.clone(), tx);
                        }
                    }),
                )
            }
            recent::RecentKind::Folder => {
                let a11y_label = format!("{} · {}", entry.display_name, entry.display_path);
                let open_path = entry.path.clone();
                theme::recent_row(
                    theme::RecentRow {
                        key: &primary_key,
                        glyph: if remote.is_some() {
                            &theme::SERVER
                        } else {
                            &theme::FOLDER
                        },
                        display_name: &entry.display_name,
                        source_prefix: Some(source_prefix),
                        display_path: &entry.display_path,
                        literal_subtitle: true,
                        relative_time: rel.as_deref(),
                        open_badge,
                        open_elsewhere,
                        a11y_label: &a11y_label,
                        disabled: recent_disabled,
                    },
                    Some(trigger),
                    source_action(props.scope, l, move |s, tx| {
                        launcher::choose_project(s, &open_path, tx);
                    }),
                )
            }
            recent::RecentKind::SideCar(sidecar) => {
                let subtitle = if sidecar.status.is_running() {
                    entry.display_path.clone()
                } else {
                    format!("{} · {}", entry.display_path, t("sidecars.status.stopped"))
                };
                let a11y_label = format!("{} · {}", entry.display_name, subtitle);
                let id = sidecar.id.clone();
                theme::recent_row(
                    theme::RecentRow {
                        key: &primary_key,
                        glyph: &theme::SIDECAR,
                        display_name: &entry.display_name,
                        source_prefix: None,
                        display_path: &subtitle,
                        literal_subtitle: false,
                        relative_time: rel.as_deref(),
                        open_badge,
                        open_elsewhere: None,
                        a11y_label: &a11y_label,
                        disabled: open_disabled || !sidecar.status.is_running(),
                    },
                    Some(trigger),
                    source_action(props.scope, l, move |s, tx| {
                        launcher::remote_sidecars::open_recent_by_id(s, &id, tx);
                    }),
                )
            }
        };
        list = list.child(row);
    }
    list
}

pub(super) fn recent_card(s: &State, l: &launcher::Launcher, props: RecentCard<'_>) -> El {
    let remote = l.saved_server.as_ref();
    let (host_icon, host_label) = sources::source_display(s, l);
    let computer = remote.is_none() && props.shown.iter().any(|id| id == "computer");
    let (source_icon, source_label) = match props.selected_device {
        Some(device) if remote.is_some() => (sources::device_icon(device), device.label.clone()),
        Some(device) => {
            let mut labels: Vec<_> = computer
                .then_some(host_label.as_str())
                .into_iter()
                .collect();
            labels.extend(
                props
                    .phones
                    .iter()
                    .filter(|device| props.shown.contains(&device.id))
                    .map(|device| device.label.as_str()),
            );
            let icon = if computer {
                host_icon
            } else {
                sources::device_icon(device)
            };
            (icon, labels.join(", "))
        }
        None => (host_icon, host_label.clone()),
    };

    // Right card: Recent tabs (or inline connecting/approval/sign-in controls for the selected
    // saved server while the left Sources list remains interactive).
    let remote_inline = remote.filter(|_| remote::needs_inline_panel(l));
    let history_failed = remote.is_some() && l.remote_recents.failed;
    let retry_sidecar = launcher::remote_sidecars::can_retry(l);
    let retry = (remote_inline.is_none() && (l.projects_stale || history_failed || retry_sidecar))
        .then(|| {
            theme::subtle_button(
                "refresh-projects",
                t("sessionList.loadError.retry"),
                l.pending
                    || (!retry_sidecar
                        && (l.projects_refresh.is_some() || l.remote_recents.flight.is_some()))
                    || props.waiting,
                source_action(props.scope, l, move |s, tx| {
                    if retry_sidecar {
                        launcher::remote_sidecars::retry_open(s, tx);
                    } else {
                        launcher::refresh_projects(s);
                    }
                }),
            )
        });
    let indicator = match (remote, props.selected_device) {
        (Some(server), None) => remote::info_button(s, server, &source_label),
        _ => theme::source_indicator(source_icon, &source_label),
    };
    let recent_header_right = Some(theme::recent_header_right(retry, indicator));

    let (recent_count, recent_toolbar, recent_body) = if let Some(selected) = remote_inline {
        (None, None, remote::panel(s, l, selected, props.busy))
    } else {
        let all_recents = recent::collect_recent_entries(s);
        let has_recents = !all_recents.is_empty();
        let recents: Vec<_> = all_recents
            .into_iter()
            .filter(|entry| {
                let host = match &entry.kind {
                    recent::RecentKind::Device(target) => target.source.as_str(),
                    _ => "",
                };
                recent::matches_query(
                    &l.recent_query.text,
                    &[&entry.display_name, &entry.path, &entry.display_path, host],
                )
            })
            .collect();
        let count = Some(recent::format_item_count(recents.len()));
        let source_prefix = format!("{host_label} ·");
        let recent_disabled =
            l.pending || props.waiting || l.connection.is_none() || l.authentication_required;

        let recent_filter = has_recents.then(|| recent_filter_bar(l, props.scope));
        let remote_err = remote
            .and(l.error)
            .map(|error| theme::remote_error(t(error)));
        let content = if !has_recents {
            let browse_btn = theme::browse_folders_button(
                "recent-empty-browse",
                props.browse_folder_label,
                props.browse_folder_help.to_owned(),
                recent_disabled,
                source_action(props.scope, l, launcher::browse),
            );
            let message = if history_failed {
                t("integrations.line.failed")
            } else {
                t("newInstanceLauncher.empty")
            };
            theme::recent_empty_state(message, Some(browse_btn))
        } else if recents.is_empty() {
            rune_theme_codenomad::feedback::EmptyState::row(t("newInstanceLauncher.noMatch"))
                .pad(Space::Lg)
                .centered()
                .build()
        } else {
            recent_list(s, l, &props, &recents, &source_prefix, recent_disabled)
        };
        let body = if !props.server_phones.is_empty()
            && props.selected_device.is_none()
            && l.recent_query.text.trim().is_empty()
        {
            col()
                .full_width()
                .children(remote_err)
                .children(props.server_phones.iter().map(|device| {
                    sources::device_row(props.scope, l, props.shown, props.switch_blocked, device)
                }))
                .child(content)
        } else if let Some(err) = remote_err {
            col().full_width().child(err).child(content)
        } else {
            content
        };
        (count, recent_filter, body)
    };

    theme::card_with_toolbar(
        theme::RECENT_CARD_KEY,
        t("newInstanceLauncher.recentTitle"),
        t("newInstanceLauncher.recentTitle"),
        recent_count,
        recent_header_right,
        recent_toolbar,
        recent_body,
        None,
        true,
    )
}
