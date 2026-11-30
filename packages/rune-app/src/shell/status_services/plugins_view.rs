//! Right-panel Status: Plugins section view (ST4: human display names, real runtime state
//! subtitles, compact `…` overflow menus, green switches under GLOBAL/PROJET, compact `+` button).
use super::{
    plugins::PluginsPanel,
    plugins_cards::{add_source_panel, remove_confirm_card, system_attention_block},
};
use crate::{State, screen, strings::t};
use codenomad_client::{
    plugins::{
        ActivationControl, ConfigScope, RemovalTarget, RuntimeEntry, RuntimeSource, RuntimeState,
        Scope, ScopeRuleState, Snapshot,
    },
    settings::integrations::{
        ConnectionState, HostState, IntegrationFamily, IntegrationView,
        RuntimeState as IntegrationRuntimeState,
    },
};
use rune::{El, Tx, col, row};
use rune_theme_codenomad::{
    Space, attachment, git_panel,
    layout::Layout,
    settings, shell,
    status_panel::{self, PluginStateTone},
};

const PLUGINS_INFO_KEY: &str = "plugins";

pub(super) fn view(s: &State) -> Option<El> {
    let panel = &s.status_services.plugins;
    panel.backend.as_ref()?;
    let mut body = col().full_width().separate(Space::Sm);
    if panel.expanded {
        let reading = panel.reading();
        let locked = panel.mutations_locked();
        let controls_available = panel
            .snapshot
            .as_ref()
            .is_some_and(|snap| snap.controls_available);

        body = body.child(header_row(s, panel, reading, locked, controls_available));

        if let Some(err) = &panel.feedback_error {
            body = body.child(settings::palette::save_error(err).key("plugins-feedback-error"));
        }
        if panel.failed && panel.snapshot.is_some() {
            body = body.child(
                settings::palette::save_error(t("instanceServiceStatus.plugins.errors.refresh"))
                    .key("plugins-refresh-error"),
            );
        }

        if let Some(snap) = &panel.snapshot
            && let Some(attention) = system_attention_block(s, panel, snap)
        {
            body = body.child(attention);
        }

        if panel.add_open && controls_available {
            body = body.child(add_source_panel(s, panel, locked));
        }

        if let Some(confirm) = &panel.confirm_remove {
            body = body.child(remove_confirm_card(
                s,
                &confirm.removal,
                locked,
                panel.remove_ready(),
            ));
        }

        if panel.snapshot.is_none() {
            if panel.unsupported {
                body = body.child(
                    git_panel::note(t("instanceServiceStatus.plugins.empty"), "status")
                        .key("plugins-status"),
                );
            } else if panel.failed && !reading {
                body = body.child(
                    settings::palette::save_error(t("instanceServiceStatus.plugins.errors.load"))
                        .key("plugins-load-error"),
                );
            } else {
                body = body.child(
                    git_panel::note(t("instanceServiceStatus.plugins.loading"), "status")
                        .key("plugins-status"),
                );
            }
        } else if let Some(snap) = &panel.snapshot {
            body = body.child(rows_list(s, panel, snap, locked));
        }
    }
    let title = t("instanceShell.rightPanel.sections.plugins");
    let info = crate::shell::right_panel::section_info_tip(
        s,
        "status-plugins-info",
        PLUGINS_INFO_KEY,
        title,
        t("instanceShell.rightPanel.sections.plugins.tooltip"),
    );
    Some(crate::shell::right_panel::status_section(
        s,
        "status-plugins",
        title,
        panel.expanded,
        Some(info),
        panel.expanded.then_some(body),
        screen::action(&s.input_scope, |s| {
            s.status_services.plugins.toggle_section();
            crate::shell::right_panel::close_info_tip(s, PLUGINS_INFO_KEY);
        }),
    ))
}

fn header_row(
    s: &State,
    panel: &PluginsPanel,
    reading: bool,
    locked: bool,
    controls_available: bool,
) -> El {
    let scope_refresh = s.input_scope.clone();
    let mut actions = row().separate(Space::Xs).child(
        status_panel::compact_icon_button(
            &git_panel::REFRESH_CW,
            t("instanceServiceStatus.plugins.refresh"),
            !panel.online || reading || panel.write_active,
            false,
            move |s: &mut State, _tx: &mut Tx| {
                if s.current_scope(&scope_refresh) {
                    s.status_services.plugins.request_refresh();
                }
            },
        )
        .key("plugins-refresh"),
    );
    if controls_available {
        let scope_add = s.input_scope.clone();
        actions = actions.child(
            status_panel::compact_icon_button(
                &status_panel::PLUS,
                t("instanceServiceStatus.plugins.sources.add"),
                locked,
                panel.add_open,
                move |s: &mut State, _tx: &mut Tx| {
                    if s.current_scope(&scope_add) {
                        s.status_services.plugins.open_add();
                    }
                },
            )
            .key("plugins-add-toggle"),
        );
    }
    let project_available = panel
        .snapshot
        .as_ref()
        .is_none_or(Snapshot::project_available);
    status_panel::plugins_header_row(
        actions,
        t(Scope::Global.i18n_key()),
        t(Scope::Project.i18n_key()),
        (!project_available).then(|| t("instanceServiceStatus.plugins.scope.unavailable")),
    )
}

fn rows_list(s: &State, panel: &PluginsPanel, snap: &Snapshot, locked: bool) -> El {
    let controls: Vec<&ActivationControl> = snap.visible_controls().collect();
    let unmatched_rt: Vec<&RuntimeEntry> = snap.unmatched_runtime().collect();
    let mut pending_targets: Vec<&str> = snap
        .unmatched_sources()
        .into_iter()
        .map(|src| src.target.as_str())
        .collect();
    for spec in panel.pending_specs_for(snap) {
        if !pending_targets.contains(&spec) {
            pending_targets.push(spec);
        }
    }
    if controls.is_empty() && unmatched_rt.is_empty() && pending_targets.is_empty() {
        return git_panel::note(t("instanceServiceStatus.plugins.empty"), "status")
            .key("plugins-status");
    }
    let mut list = col().full_width().separate(Space::Xs);
    for control in controls {
        list = list.child(control_row(s, panel, snap, control, locked));
    }
    for entry in unmatched_rt {
        list = list.child(runtime_row(s, panel, snap, entry, locked));
    }
    for target in pending_targets {
        list = list.child(source_row(s, panel, snap, target, locked));
    }
    list
}

fn control_row(
    s: &State,
    panel: &PluginsPanel,
    snap: &Snapshot,
    control: &ActivationControl,
    locked: bool,
) -> El {
    let integration = panel.recognized_integration_for_control(snap, control);
    let display_name = integration
        .map(|entry| entry.display_name.as_str())
        .unwrap_or(&control.id);
    let version = integration
        .and_then(|entry| entry.version.clone())
        .or_else(|| {
            control
                .runtime
                .as_ref()
                .and_then(RuntimeEntry::display_version)
        });
    let details = control_details(control, snap, integration);
    let failed = control
        .runtime
        .as_ref()
        .is_some_and(|r| matches!(r.state, RuntimeState::Failed { .. }));

    let state_line = integration.map(integration_state_line);
    let connection_info = integration.map(integration_connection_message);
    let removals = snap.removable_for_control(control);
    let pkg = control.runtime.as_ref().map(|r| &r.source);
    let overflow_key = format!("ctrl:{}", control.id);
    let (overflow_trigger, overflow_menu) = row_overflow(
        s,
        panel,
        &overflow_key,
        display_name,
        snap.controls_available.then_some(pkg).flatten(),
        if snap.controls_available {
            &removals
        } else {
            &[]
        },
        integration.and_then(|e| e.docs.as_deref()),
        connection_info.as_deref(),
        false,
        locked,
    );

    let is_integration = integration.is_some();
    let global_sw = (!control.orphan).then(|| {
        scope_switch(
            s,
            snap,
            control,
            display_name,
            Scope::Global,
            locked,
            false,
            None,
            is_integration,
        )
    });
    let project_locked = integration.is_some_and(|e| e.family == IntegrationFamily::Native);
    let project_sw = (!control.orphan).then(|| {
        scope_switch(
            s,
            snap,
            control,
            display_name,
            Scope::Project,
            locked,
            project_locked,
            project_locked.then(|| t("integrations.section.scopeGlobalOnly")),
            is_integration,
        )
    });

    let leading = failed.then(|| shell::status_dot(shell::ServiceDot::Error));
    let badge = failed
        .then(|| settings::palette::save_error(t("instanceServiceStatus.plugins.runtime.failed")));

    status_panel::plugin_control_row(
        format!("plugin-row-{}", control.id),
        display_name,
        version.as_deref(),
        &details,
        leading,
        badge,
        overflow_trigger,
        global_sw,
        project_sw,
        state_line
            .as_ref()
            .map(|(text, tone)| (text.as_str(), *tone)),
        overflow_menu,
    )
}

fn runtime_row(
    s: &State,
    panel: &PluginsPanel,
    snap: &Snapshot,
    entry: &RuntimeEntry,
    locked: bool,
) -> El {
    let target_key = match &entry.source {
        RuntimeSource::Package { target, .. } => target.as_str(),
        RuntimeSource::Local { path } => path.as_str(),
        _ => entry.id.as_deref().unwrap_or(&entry.key),
    };
    let integration = panel.recognized_integration_for_target(snap, target_key);
    let title = integration
        .map(|i| i.display_name.as_str())
        .or(entry.id.as_deref())
        .unwrap_or(&entry.key);
    let version = integration
        .and_then(|i| i.version.clone())
        .or_else(|| entry.display_version());
    let details = runtime_details(entry, integration);
    let failed = matches!(entry.state, RuntimeState::Failed { .. });
    let removals = match &entry.source {
        RuntimeSource::Package { target, .. } if snap.controls_available => {
            snap.removable_for_target(target)
        }
        _ => Vec::new(),
    };
    let overflow_key = format!("rt:{}", entry.key);
    let (overflow_trigger, overflow_menu) = row_overflow(
        s,
        panel,
        &overflow_key,
        title,
        snap.controls_available.then_some(&entry.source),
        &removals,
        integration.and_then(|i| i.docs.as_deref()),
        integration.map(integration_connection_message).as_deref(),
        false,
        locked,
    );
    let state_line = integration.map(integration_state_line);
    let leading = failed.then(|| shell::status_dot(shell::ServiceDot::Error));
    let badge = failed
        .then(|| settings::palette::save_error(t("instanceServiceStatus.plugins.runtime.failed")));

    status_panel::plugin_control_row(
        format!("plugin-rt-{}", entry.key),
        title,
        version.as_deref(),
        &details,
        leading,
        badge,
        overflow_trigger,
        None,
        None,
        state_line
            .as_ref()
            .map(|(text, tone)| (text.as_str(), *tone)),
        overflow_menu,
    )
}

fn source_row(s: &State, panel: &PluginsPanel, snap: &Snapshot, target: &str, locked: bool) -> El {
    let integration = panel.recognized_integration_for_target(snap, target);
    let name = integration
        .map(|i| i.display_name.as_str())
        .unwrap_or(target);
    let installing = panel.is_install_pending(&snap.directory, target);
    let removals = if snap.controls_available {
        snap.removable_for_target(target)
    } else {
        Vec::new()
    };
    let details = t("instanceServiceStatus.plugins.source.package").replace("{source}", target);
    let status_key = if installing {
        "instanceServiceStatus.plugins.sources.pendingLabel"
    } else {
        "instanceServiceStatus.plugins.sources.unconfirmedLabel"
    };
    let badge = Some(attachment::status_badge(t(status_key)));
    let overflow_key = format!("src:{target}");
    let (overflow_trigger, overflow_menu) = row_overflow(
        s,
        panel,
        &overflow_key,
        name,
        None,
        &removals,
        integration.and_then(|i| i.docs.as_deref()),
        None,
        !installing,
        locked,
    );
    status_panel::plugin_control_row(
        format!("plugin-src-{target}"),
        name,
        None,
        &details,
        None,
        badge,
        overflow_trigger,
        None,
        None,
        None,
        overflow_menu,
    )
}

#[allow(clippy::too_many_arguments)]
fn scope_switch(
    s: &State,
    snap: &Snapshot,
    control: &ActivationControl,
    display_name: &str,
    scope: Scope,
    locked: bool,
    scope_locked: bool,
    locked_reason: Option<&str>,
    is_integration: bool,
) -> El {
    let available = snap.scope_available(scope);
    let checked = control.checked(scope);
    let next_enabled = !checked;
    let plugin_id = control.id.clone();
    let managed = control.managed_by_codenomad;
    let aria = t("instanceServiceStatus.plugins.toggleAriaLabel").replace(
        "{name}",
        &format!("{display_name} — {}", t(scope.i18n_key())),
    );
    let tone = if is_integration {
        status_panel::SwitchTone::Accent
    } else {
        status_panel::SwitchTone::Success
    };
    let mut sw = status_panel::activation_switch(
        &aria,
        checked,
        locked || !available,
        scope_locked,
        tone,
        screen::action(&s.input_scope, move |s| {
            let wake = s.wake.clone();
            s.status_services.plugins.toggle_activation(
                plugin_id.clone(),
                scope,
                next_enabled,
                managed,
                &wake,
            );
        }),
    )
    .key(format!("plugin-switch-{}-{}", control.id, scope.as_str()));
    if let Some(reason) = locked_reason {
        sw = sw.help(reason).description(reason);
    } else if scope == Scope::Global && control.project != ScopeRuleState::Default {
        let hint = t("instanceServiceStatus.plugins.globalOverridden");
        sw = sw.help(hint).description(hint);
    }
    sw
}

#[allow(clippy::too_many_arguments)]
fn row_overflow(
    s: &State,
    panel: &PluginsPanel,
    overflow_key: &str,
    display_name: &str,
    source: Option<&RuntimeSource>,
    removals: &[RemovalTarget],
    docs_url: Option<&str>,
    connection_info: Option<&str>,
    include_refresh: bool,
    locked: bool,
) -> (Option<El>, Option<El>) {
    let has_pkg = matches!(source, Some(RuntimeSource::Package { .. }));
    let has_items = has_pkg
        || !removals.is_empty()
        || docs_url.is_some()
        || include_refresh
        || connection_info.is_some();
    if !has_items {
        return (None, None);
    }
    let open = panel.open_overflow_key.as_deref() == Some(overflow_key);
    let trigger_key = format!("plugin-actions-{overflow_key}");
    let toggle_key = overflow_key.to_owned();
    let trigger_label =
        t("instanceServiceStatus.plugins.system.details").replace("{name}", display_name);
    let scope_toggle = s.input_scope.clone();
    let trigger = status_panel::compact_ghost_icon_button(
        &status_panel::MORE_HORIZONTAL,
        &trigger_label,
        false,
        open,
        move |s: &mut State, _tx: &mut Tx| {
            if s.current_scope(&scope_toggle) {
                s.status_services
                    .plugins
                    .toggle_overflow(toggle_key.clone());
            }
        },
    )
    .key(trigger_key.clone());

    if !open {
        return (Some(trigger), None);
    }

    let mut items = Vec::new();
    if let Some(url) = docs_url {
        let url_owned = url.to_owned();
        let scope_docs = s.input_scope.clone();
        items.push(status_panel::plugin_overflow_item(
            format!("plugin-docs-{overflow_key}"),
            t("integrations.docs"),
            None,
            false,
            move |s: &mut State, tx: &mut Tx| {
                if s.current_scope(&scope_docs) {
                    s.status_services.plugins.open_overflow_key = None;
                    let _ = tx.open_url(&url_owned);
                }
            },
        ));
    }

    if let Some(RuntimeSource::Package {
        target,
        outdated,
        updating,
        ..
    }) = source
    {
        let busy =
            locked || *updating || panel.package_busy(target) || panel.package_unconfirmed(target);
        let key_name = if *outdated {
            "settings.pluginPackages.update"
        } else {
            "settings.pluginPackages.check"
        };
        let label = t(key_name).replace("{target}", target);
        let target_id = target.clone();
        let is_update = *outdated;
        let help = t("settings.pluginPackages.shared");
        let scope_pkg = s.input_scope.clone();
        items.push(status_panel::plugin_overflow_item(
            format!("plugin-pkg-{target}"),
            &label,
            Some(help),
            busy,
            move |s: &mut State, _tx: &mut Tx| {
                if s.current_scope(&scope_pkg) {
                    s.status_services.plugins.open_overflow_key = None;
                    let wake = s.wake.clone();
                    s.status_services
                        .plugins
                        .run_package(target_id.clone(), is_update, &wake);
                }
            },
        ));
    }

    for removal in removals {
        let scope_label = t(removal.scope.i18n_key());
        let label =
            t("instanceServiceStatus.plugins.sources.remove").replace("{scope}", scope_label);
        let item = removal.clone();
        let item_key = format!(
            "plugin-remove-{}-{}",
            removal.scope.as_str(),
            removal.target
        );
        let return_key = trigger_key.clone();
        let scope_rm = s.input_scope.clone();
        items.push(status_panel::plugin_overflow_item(
            item_key,
            &label,
            None,
            locked,
            move |s: &mut State, tx: &mut Tx| {
                if s.current_scope(&scope_rm) {
                    s.status_services.plugins.open_overflow_key = None;
                    s.status_services.plugins.request_remove_confirm(
                        item.clone(),
                        return_key.clone(),
                        tx,
                    );
                }
            },
        ));
    }

    if include_refresh {
        let disabled = !panel.online || panel.reading() || panel.write_active;
        let scope_ref = s.input_scope.clone();
        items.push(status_panel::plugin_overflow_item(
            format!("plugin-src-refresh-{overflow_key}"),
            t("settings.providers.refresh"),
            None,
            disabled,
            move |s: &mut State, _tx: &mut Tx| {
                if s.current_scope(&scope_ref) {
                    s.status_services.plugins.open_overflow_key = None;
                    s.status_services.plugins.request_refresh();
                }
            },
        ));
    }

    let scope_close = s.input_scope.clone();
    let return_on_close = trigger_key.clone();
    let menu = status_panel::plugin_overflow_menu(
        format!("plugin-menu-{overflow_key}"),
        connection_info,
        items,
        move |s: &mut State, tx: &mut Tx| {
            if s.current_scope(&scope_close) {
                s.status_services.plugins.open_overflow_key = None;
                tx.return_focus(return_on_close.clone(), false);
            }
        },
    );
    (Some(trigger), Some(menu))
}

fn integration_state_line(entry: &IntegrationView) -> (String, PluginStateTone) {
    let app = entry.app.name.as_str();
    match entry.state {
        IntegrationRuntimeState::Inactive => (
            t("integrations.line.inactive").to_owned(),
            PluginStateTone::Info,
        ),
        IntegrationRuntimeState::Failed => (
            t("integrations.line.failed").to_owned(),
            PluginStateTone::Warning,
        ),
        IntegrationRuntimeState::NonConforming => (
            t("integrations.state.nonConforming").to_owned(),
            PluginStateTone::Warning,
        ),
        IntegrationRuntimeState::Unsupported => (
            t("integrations.line.unsupported").to_owned(),
            PluginStateTone::Info,
        ),
        IntegrationRuntimeState::Unknown | IntegrationRuntimeState::Absent => (
            t("integrations.line.unknown").to_owned(),
            PluginStateTone::Info,
        ),
        IntegrationRuntimeState::Ok => match entry.family {
            IntegrationFamily::VendorMcp => {
                let connected = entry
                    .status
                    .as_ref()
                    .and_then(|st| st.connection.as_ref())
                    .is_some_and(|c| c.state == Some(ConnectionState::Connected));
                let key = if connected {
                    "integrations.connection.detected"
                } else {
                    "integrations.connection.absent"
                };
                (t(key).replace("{app}", app), PluginStateTone::Info)
            }
            IntegrationFamily::Api => {
                let connected = entry
                    .status
                    .as_ref()
                    .and_then(|st| st.connection.as_ref())
                    .is_some_and(|c| c.state == Some(ConnectionState::Connected));
                let key = if connected {
                    "integrations.connection.connected"
                } else {
                    "integrations.connection.disconnected"
                };
                (t(key).replace("{app}", app), PluginStateTone::Info)
            }
            IntegrationFamily::Native => {
                let host = entry
                    .status
                    .as_ref()
                    .and_then(|st| st.host.as_ref())
                    .map(|h| h.state);
                match host {
                    Some(HostState::Unsupported) => (
                        t("integrations.line.unsupported").to_owned(),
                        PluginStateTone::Info,
                    ),
                    Some(HostState::Absent) => (
                        t("integrations.attention.hostAbsent").replace("{app}", app),
                        PluginStateTone::Info,
                    ),
                    Some(HostState::Outdated) => (
                        t("integrations.attention.hostOutdated").replace("{app}", app),
                        PluginStateTone::Info,
                    ),
                    Some(HostState::Incompatible) => (
                        t("integrations.attention.incompatible").replace("{app}", app),
                        PluginStateTone::Warning,
                    ),
                    Some(HostState::Unknown) => (
                        t("integrations.connection.hostClosed").replace("{app}", app),
                        PluginStateTone::Info,
                    ),
                    _ => {
                        let offers = entry
                            .status
                            .as_ref()
                            .and_then(|st| st.connection.as_ref())
                            .and_then(|c| c.offers)
                            .unwrap_or(0);
                        if offers == 0 {
                            (
                                t("integrations.connection.noOffer").replace("{app}", app),
                                PluginStateTone::Info,
                            )
                        } else if offers == 1 {
                            (
                                t("integrations.connection.offers.one").replace("{app}", app),
                                PluginStateTone::Info,
                            )
                        } else {
                            (
                                t("integrations.connection.offers.other")
                                    .replace("{app}", app)
                                    .replace("{count}", &offers.to_string()),
                                PluginStateTone::Info,
                            )
                        }
                    }
                }
            }
        },
    }
}

fn integration_connection_message(entry: &IntegrationView) -> String {
    let app = entry.app.name.as_str();
    if entry.state != IntegrationRuntimeState::Ok {
        return t("integrations.connection.unknown").replace("{app}", app);
    }
    match entry.family {
        IntegrationFamily::Native => {
            let host = entry
                .status
                .as_ref()
                .and_then(|st| st.host.as_ref())
                .map(|h| h.state);
            if host == Some(HostState::Unsupported) {
                return t("integrations.connection.unsupported").replace("{app}", app);
            }
            let offers = entry
                .status
                .as_ref()
                .and_then(|st| st.connection.as_ref())
                .and_then(|c| c.offers)
                .unwrap_or(0);
            if offers == 1 {
                t("integrations.connection.offers.one").replace("{app}", app)
            } else if offers > 1 {
                t("integrations.connection.offers.other")
                    .replace("{app}", app)
                    .replace("{count}", &offers.to_string())
            } else if host == Some(HostState::Unknown) {
                t("integrations.connection.hostClosed").replace("{app}", app)
            } else {
                t("integrations.connection.noOffer").replace("{app}", app)
            }
        }
        IntegrationFamily::VendorMcp => {
            let connected = entry
                .status
                .as_ref()
                .and_then(|st| st.connection.as_ref())
                .is_some_and(|c| c.state == Some(ConnectionState::Connected));
            t(if connected {
                "integrations.connection.detected"
            } else {
                "integrations.connection.absent"
            })
            .replace("{app}", app)
        }
        IntegrationFamily::Api => {
            let connected = entry
                .status
                .as_ref()
                .and_then(|st| st.connection.as_ref())
                .is_some_and(|c| c.state == Some(ConnectionState::Connected));
            t(if connected {
                "integrations.connection.connected"
            } else {
                "integrations.connection.disconnected"
            })
            .replace("{app}", app)
        }
    }
}

fn control_details(
    control: &ActivationControl,
    snap: &Snapshot,
    integration: Option<&IntegrationView>,
) -> String {
    let kind_key = if integration.is_some() {
        "instanceServiceStatus.plugins.kind.integration"
    } else {
        "instanceServiceStatus.plugins.kind.plugin"
    };
    let mut lines = vec![t(kind_key).replace("{id}", &control.id)];
    if let Some(rt) = &control.runtime {
        lines.extend(runtime_detail_lines(rt));
        if rt.gui_feature {
            let non_global = snap.configured_sources.iter().any(|src| {
                src.scope != ConfigScope::Global
                    && (src.plugin_id.as_deref() == Some(control.id.as_str())
                        || matches!(&rt.source, RuntimeSource::Package { target, .. } if target == &src.target))
            });
            if non_global {
                lines.push(t("instanceServiceStatus.plugins.sources.guiGlobalOnly").to_owned());
            }
        }
    }
    if let Some(entry) = integration
        && let Some(part) = entry
            .status
            .as_ref()
            .and_then(|st| st.host.as_ref())
            .and_then(|h| h.part_version.as_deref())
    {
        lines.push(
            t("integrations.partVersion")
                .replace("{app}", &entry.app.name)
                .replace("{version}", part),
        );
    }
    if control.project != ScopeRuleState::Default {
        lines.push(t("instanceServiceStatus.plugins.globalOverridden").to_owned());
    }
    lines.join("\n")
}

fn runtime_details(entry: &RuntimeEntry, integration: Option<&IntegrationView>) -> String {
    let mut lines = Vec::new();
    if let Some(int) = integration {
        lines.push(
            t("instanceServiceStatus.plugins.kind.integration").replace("{id}", &int.display_name),
        );
    } else if let Some(id) = &entry.id {
        lines.push(t("instanceServiceStatus.plugins.kind.plugin").replace("{id}", id));
    }
    lines.extend(runtime_detail_lines(entry));
    lines.join("\n")
}

fn runtime_detail_lines(entry: &RuntimeEntry) -> Vec<String> {
    let mut lines = Vec::new();
    match &entry.source {
        RuntimeSource::Package {
            target,
            version,
            revision,
            outdated,
            ..
        } => {
            lines.push(
                t("instanceServiceStatus.plugins.source.package").replace("{source}", target),
            );
            if let Some(ver) = version {
                lines.push(
                    t("instanceServiceStatus.plugins.sources.version").replace("{version}", ver),
                );
            }
            if let Some(rev) = revision {
                lines.push(
                    t("instanceServiceStatus.plugins.sources.commit").replace("{commit}", rev),
                );
            }
            if *outdated {
                lines.push(t("instanceServiceStatus.plugins.sources.outdated").to_owned());
            }
        }
        RuntimeSource::Local { path } => {
            lines.push(t("instanceServiceStatus.plugins.source.local").replace("{source}", path));
        }
        RuntimeSource::Builtin => {
            lines.push(t("instanceServiceStatus.plugins.source.builtin").to_owned());
        }
        RuntimeSource::Sdk => {
            lines.push(t("instanceServiceStatus.plugins.source.sdk").to_owned());
        }
    }
    if let RuntimeState::Failed { error, error_ref } = &entry.state {
        let failed = t("instanceServiceStatus.plugins.runtime.failed");
        if let Some(detail) = error {
            lines.push(format!("{failed} — {detail}"));
        } else {
            lines.push(failed.to_owned());
        }
        if let Some(reference) = error_ref {
            lines.push(
                t("instanceServiceStatus.plugins.sources.failureRef").replace("{ref}", reference),
            );
        }
    }
    lines
}
