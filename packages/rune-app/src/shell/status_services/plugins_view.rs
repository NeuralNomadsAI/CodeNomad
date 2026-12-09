//! Right-panel Status: Plugins section view.
pub(super) mod catalog;
mod menu;

use super::{
    plugins::{PluginsPanel, integration_matches_source},
    plugins_cards::{add_source_panel, remove_confirm_card, system_attention_block},
};
use crate::{State, screen, settings::integrations::connection_text, strings::t};
use codenomad_client::{
    plugins::{
        ActivationControl, ConfigScope, ConfiguredSource, RemovalTarget, RuntimeEntry,
        RuntimeSource, RuntimeState, Scope, ScopeRuleState, Snapshot,
    },
    settings::integrations::{
        ConnectionState, HostState, IntegrationFamily, IntegrationView,
        RuntimeState as IntegrationRuntimeState,
    },
};
use rune::{El, Tx, col, row};
use rune_theme_codenomad::{
    Space, git_panel,
    layout::Layout,
    shell,
    status_panel::{self, PluginStateTone},
};

const PLUGINS_INFO_KEY: &str = "plugins";

fn plugins_has_items(panel: &PluginsPanel, snap: &Snapshot) -> bool {
    snap.visible_controls().next().is_some()
        || snap.unmatched_runtime().next().is_some()
        || !snap.unmatched_sources().is_empty()
        || !panel.pending_specs_for(snap).is_empty()
        || snap.controls_available
}

fn active_plugins_count(snap: &Snapshot) -> usize {
    let active_controls = snap
        .visible_controls()
        .into_iter()
        .filter(|control| {
            control
                .runtime
                .as_ref()
                .is_some_and(|rt| matches!(rt.state, RuntimeState::Active))
        })
        .count();
    let active_unmatched = snap
        .unmatched_runtime()
        .into_iter()
        .filter(|rt| matches!(rt.state, RuntimeState::Active))
        .count();
    active_controls + active_unmatched
}

pub(super) fn view(s: &State) -> Option<El> {
    let panel = &s.status_services.plugins;
    panel.backend.as_ref()?;
    let has_error = panel.failed || panel.feedback_error.is_some();
    if !has_error {
        if panel.unsupported {
            return None;
        }
        match &panel.snapshot {
            None => return None,
            Some(snap) if !plugins_has_items(panel, snap) => return None,
            Some(_) => {}
        }
    }
    let collapsed_summary = if panel.expanded {
        None
    } else {
        panel.snapshot.as_ref().map(|snap| {
            let active = active_plugins_count(snap);
            format!("{active} {}", t("instanceShell.automations.status.active"))
        })
    };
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
            body = body.child(
                rune_theme_codenomad::feedback::inline_error(err).key("plugins-feedback-error"),
            );
        }
        if panel.failed && panel.snapshot.is_some() {
            body = body.child(
                rune_theme_codenomad::feedback::inline_error(t(
                    "instanceServiceStatus.plugins.errors.refresh",
                ))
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
            body = body.children(status_panel::plugin_confirmation(remove_confirm_card(
                s,
                &confirm.removal,
                locked,
                panel.remove_ready(),
            )));
        }

        if panel.snapshot.is_none() {
            if panel.failed && !reading {
                body = body.child(
                    rune_theme_codenomad::feedback::inline_error(t(
                        "instanceServiceStatus.plugins.errors.load",
                    ))
                    .key("plugins-load-error"),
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
    Some(crate::shell::right_panel::status_section_with_header(
        s,
        "status-plugins",
        title,
        panel.expanded,
        None,
        collapsed_summary.as_deref(),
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
        status_panel::compact_icon_action(
            &git_panel::REFRESH_CW,
            t("instanceServiceStatus.plugins.refresh"),
            !panel.online || reading || panel.write_active,
            move |s: &mut State, _tx: &mut Tx| {
                if s.current_scope(&scope_refresh) {
                    s.status_services.plugins.request_refresh();
                }
            },
        )
        .key("plugins-refresh"),
    );
    if controls_available {
        actions = actions.child(menu::add_button(s, panel, locked));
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
    let mut sources = snap.unmatched_sources();
    let mut pending = panel.pending_specs_for(snap);
    if controls.is_empty() && unmatched_rt.is_empty() && sources.is_empty() && pending.is_empty() {
        return git_panel::note(t("instanceServiceStatus.plugins.empty"), "status")
            .key("plugins-status");
    }
    let mut list = col().full_width().separate(Space::Xs);
    for control in controls {
        let integration = panel.recognized_integration_for_control(snap, control);
        let mut removals = snap.removable_for_control(control);
        if let Some(entry) = integration.filter(|_| control.runtime.is_none()) {
            sources.retain(|source| {
                if source.plugin_id.is_none() && integration_matches_source(snap, entry, source) {
                    removals.extend(snap.removal_for_source(source));
                    pending.retain(|spec| *spec != source.target);
                    return false;
                }
                true
            });
        }
        list = list.child(control_row(
            s,
            panel,
            snap,
            control,
            integration,
            &removals,
            locked,
        ));
    }
    for entry in unmatched_rt {
        list = list.child(runtime_row(s, panel, snap, entry, locked));
    }
    let mut rendered = std::collections::HashSet::new();
    for target in sources.iter().map(|src| src.target.as_str()).chain(pending) {
        if rendered.insert(target) {
            list = list.child(source_row(s, panel, snap, target, &sources, locked));
        }
    }
    list
}

fn control_row(
    s: &State,
    panel: &PluginsPanel,
    snap: &Snapshot,
    control: &ActivationControl,
    integration: Option<&IntegrationView>,
    removals: &[RemovalTarget],
    locked: bool,
) -> El {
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
    let connection_info = integration.map(connection_text);
    let pkg = control.runtime.as_ref().map(|r| &r.source);
    let overflow_key = format!("ctrl:{}", control.id);
    let overflow_trigger = menu::button(
        s,
        panel,
        &overflow_key,
        display_name,
        menu::Actions {
            package: snap.controls_available.then_some(pkg).flatten(),
            removals: if snap.controls_available {
                removals
            } else {
                &[]
            },
            docs: integration.and_then(|e| e.docs.as_deref()),
            connection: connection_info.as_deref(),
            host: integration,
            refresh: true,
        },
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

    let leading =
        failed.then(|| rune_theme_codenomad::status_dot::service(shell::ServiceDot::Error));
    let badge = failed.then(|| {
        rune_theme_codenomad::feedback::inline_error(t(
            "instanceServiceStatus.plugins.runtime.failed",
        ))
    });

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
    let overflow_trigger = menu::button(
        s,
        panel,
        &overflow_key,
        title,
        menu::Actions {
            package: snap.controls_available.then_some(&entry.source),
            removals: &removals,
            docs: integration.and_then(|i| i.docs.as_deref()),
            connection: None,
            host: None,
            refresh: true,
        },
        locked,
    );
    let state_line = integration.map(integration_state_line);
    let leading =
        failed.then(|| rune_theme_codenomad::status_dot::service(shell::ServiceDot::Error));
    let badge = failed.then(|| {
        rune_theme_codenomad::feedback::inline_error(t(
            "instanceServiceStatus.plugins.runtime.failed",
        ))
    });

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
    )
}

fn source_row(
    s: &State,
    panel: &PluginsPanel,
    snap: &Snapshot,
    target: &str,
    remaining: &[&ConfiguredSource],
    locked: bool,
) -> El {
    let declarations = remaining.iter().copied().filter(|src| src.target == target);
    let integration = panel.integrations.as_ref().and_then(|catalog| {
        catalog.integrations.iter().find(|entry| {
            !entry.ambiguous
                && declarations
                    .clone()
                    .any(|src| integration_matches_source(snap, entry, src))
        })
    });
    let name = integration
        .map(|i| i.display_name.as_str())
        .unwrap_or(target);
    let installing = panel.is_install_pending(&snap.directory, target);
    let removals = if snap.controls_available {
        declarations
            .filter_map(|src| snap.removal_for_source(src))
            .collect()
    } else {
        Vec::new()
    };
    let source_key = if is_local_source_target(target) {
        "instanceServiceStatus.plugins.source.local"
    } else {
        "instanceServiceStatus.plugins.source.package"
    };
    let mut details = t(source_key).replace("{source}", target);
    if !installing {
        details.push('\n');
        details.push_str(t("instanceServiceStatus.plugins.sources.unconfirmed"));
    }
    let status_key = if installing {
        "instanceServiceStatus.plugins.sources.pendingLabel"
    } else {
        "instanceServiceStatus.plugins.sources.unconfirmedLabel"
    };
    let badge = Some(rune_theme_codenomad::chip::status_badge(t(status_key)));
    let overflow_key = format!("src:{target}");
    let overflow_trigger = menu::button(
        s,
        panel,
        &overflow_key,
        name,
        menu::Actions {
            package: None,
            removals: &removals,
            docs: None,
            connection: None,
            host: None,
            refresh: !installing,
        },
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
        rune_theme_codenomad::selection_controls::SwitchTone::Accent
    } else {
        rune_theme_codenomad::selection_controls::SwitchTone::Success
    };
    let mut sw = rune_theme_codenomad::selection_controls::Switch::new(&aria, checked)
        .compact()
        .tone(tone)
        .disabled(locked || !available || scope_locked)
        .on_toggle(screen::action(&s.input_scope, move |s| {
            let wake = s.wake.clone();
            s.status_services.plugins.toggle_activation(
                plugin_id.clone(),
                scope,
                next_enabled,
                managed,
                &wake,
            );
        }))
        .build()
        .key(format!("plugin-switch-{}-{}", control.id, scope.as_str()));
    if let Some(reason) = locked_reason {
        sw = sw.help(reason).description(reason);
    } else if scope == Scope::Global && control.project != ScopeRuleState::Default {
        let hint = t("instanceServiceStatus.plugins.globalOverridden");
        sw = sw.help(hint).description(hint);
    }
    sw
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

fn is_local_source_target(target: &str) -> bool {
    let b = target.as_bytes();
    target.starts_with("./")
        || target.starts_with(".\\")
        || target.starts_with("../")
        || target.starts_with("..\\")
        || target.starts_with('/')
        || target.starts_with('\\')
        || target.starts_with('~')
        || (b.len() >= 3
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && matches!(b[2], b'/' | b'\\'))
        || b.get(..5).is_some_and(|p| p.eq_ignore_ascii_case(b"file:"))
        || b.get(..9)
            .is_some_and(|p| p.eq_ignore_ascii_case(b"git+file:"))
}
