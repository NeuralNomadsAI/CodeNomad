use crate::{Phase, State, screen, strings::t};
use rune::{El, Key, KeyEvent, Tx, col, edit::TextEdit};
use rune_theme_codenomad::{
    Space, catalogue,
    composer::{self as theme_composer, ResizeGesture, Selector, model_picker},
    interruption,
    layout::Layout,
};

fn truncate_description(desc: &str) -> String {
    let trimmed = desc.trim();
    let mut chars = trimmed.chars();
    let prefix: String = chars.by_ref().take(50).collect();
    if chars.next().is_some() {
        format!("{prefix}…")
    } else {
        prefix
    }
}

fn capitalize_first(input: &str) -> String {
    let mut chars = input.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
        None => String::new(),
    }
}

pub(super) fn prefix_from_template(locale: &str, key: &str, placeholder: &str) -> String {
    catalogue::format(locale, key, &[(placeholder, "")])
        .trim()
        .to_owned()
}

#[derive(Clone)]
pub(super) struct SelectableAgent {
    pub id: String,
    pub name: String,
    pub description: String,
    pub is_subagent: bool,
}

fn is_child_session(s: &State, agent: &crate::agent::Ui) -> bool {
    if agent.is_child {
        return true;
    }
    let Some(active_id) = crate::workspace::active_session(s) else {
        return false;
    };
    s.screen
        .launcher()
        .and_then(|l| Some((l.connection.as_ref()?, l.project.as_ref()?)))
        .is_some_and(|(backend, project)| backend.session_parent_id(project, active_id).is_some())
}

pub(super) fn selectable_agents(s: &State, agent: &crate::agent::Ui) -> Vec<SelectableAgent> {
    let is_child = is_child_session(s, agent);
    let mut out: Vec<SelectableAgent> = agent
        .selectable_agents_for(is_child)
        .into_iter()
        .map(|entry| {
            let name = if entry.name.trim().is_empty() {
                capitalize_first(&entry.id)
            } else {
                entry.name.clone()
            };
            SelectableAgent {
                id: entry.id.clone(),
                name,
                description: truncate_description(&entry.description),
                is_subagent: !entry.primary,
            }
        })
        .collect();
    if out.is_empty()
        && let Some(current) = agent.current_agent.as_deref()
        && !current.trim().is_empty()
    {
        out.push(SelectableAgent {
            id: current.to_owned(),
            name: capitalize_first(current),
            description: String::new(),
            is_subagent: false,
        });
    }
    out
}

pub(super) fn effective_agent_id<'a>(s: &State, agent: &'a crate::agent::Ui) -> Option<&'a str> {
    let is_child = is_child_session(s, agent);
    agent
        .current_agent
        .as_deref()
        .filter(|id| !id.trim().is_empty())
        .or_else(|| {
            agent
                .selectable_agents_for(is_child)
                .into_iter()
                .next()
                .map(|entry| entry.id.as_str())
        })
}

pub(super) fn current_agent_labels(
    s: &State,
    agent: &crate::agent::Ui,
) -> (String, String, String) {
    let locale = crate::strings::locale();
    let value = effective_agent_id(s, agent)
        .and_then(|id| {
            agent
                .agents
                .iter()
                .find(|entry| entry.id == id)
                .map(|entry| {
                    if entry.name.trim().is_empty() {
                        capitalize_first(&entry.id)
                    } else {
                        entry.name.clone()
                    }
                })
                .or_else(|| Some(capitalize_first(id)))
        })
        .unwrap_or_else(|| t("agentSelector.none").to_owned());
    let primary = catalogue::format(
        locale,
        "agentSelector.trigger.primary",
        &[("agent", value.as_str())],
    );
    let prefix = prefix_from_template(locale, "agentSelector.trigger.primary", "agent");
    (value, primary, prefix)
}

fn active_agent_index(s: &State, agent: &crate::agent::Ui, items: &[SelectableAgent]) -> usize {
    let current = effective_agent_id(s, agent);
    items
        .iter()
        .position(|item| current == Some(item.id.as_str()))
        .unwrap_or(0)
}

fn has_selectable_agent(s: &State, agent: &crate::agent::Ui) -> bool {
    if agent
        .current_agent
        .as_deref()
        .is_some_and(|id| !id.trim().is_empty())
    {
        return true;
    }
    let is_child = is_child_session(s, agent);
    let current = agent
        .current_agent
        .as_deref()
        .map(|value| codenomad_client::prompt_catalogue::resolve_agent_id(&agent.agents, value));
    agent
        .agents
        .iter()
        .any(|entry| is_child || entry.primary || current == Some(entry.id.as_str()))
}

pub(super) fn agent_can_open(s: &State) -> bool {
    matches!(s.phase, Phase::Ready | Phase::Streaming)
        && s.agent.as_ref().is_some_and(|agent| {
            !agent.model_locked() && (agent.known || has_selectable_agent(s, agent))
        })
}

pub(super) fn agent_menu_eligible(s: &State) -> bool {
    agent_can_open(s)
        && s.composer.thinking_picker.is_none()
        && s.agent.as_ref().is_some_and(|agent| !agent.picker)
}

fn filtered_agents(s: &State, agent: &crate::agent::Ui, query: &str) -> Vec<SelectableAgent> {
    let q = query.trim().to_lowercase();
    let all = selectable_agents(s, agent);
    if q.is_empty() {
        return all;
    }
    all.into_iter()
        .filter(|item| {
            item.id.to_lowercase().contains(&q)
                || item.name.to_lowercase().contains(&q)
                || item.description.to_lowercase().contains(&q)
        })
        .collect()
}

fn close_agent_picker(s: &mut State, focus_trigger: bool, focus_visible: bool, tx: &mut Tx) {
    s.composer.agent_picker = None;
    s.composer.agent_search = TextEdit::new("");
    if focus_trigger {
        tx.focus("composer-agent-selector", focus_visible);
    }
}

fn is_catalog_model_available(agent: &crate::agent::Ui, provider_id: &str, model_id: &str) -> bool {
    !provider_id.is_empty()
        && !model_id.is_empty()
        && (agent.models.is_empty()
            || agent.models.iter().any(|m| {
                super::model_picker::ref_pair(&m.reference) == Some((provider_id, model_id))
            }))
}

fn default_model_for_agent(
    s: &State,
    agent: &crate::agent::Ui,
    agent_id: &str,
) -> Option<serde_json::Value> {
    let pair = agent
        .agents
        .iter()
        .find(|entry| entry.id == agent_id)
        .and_then(|entry| entry.model.clone())
        .filter(|(p, m)| is_catalog_model_available(agent, p, m))
        .or_else(|| {
            super::recall::agent_model_selection(s, agent_id)
                .filter(|(p, m)| is_catalog_model_available(agent, p, m))
        })
        .or_else(|| {
            crate::settings::recent_models(s)
                .into_iter()
                .find(|(p, m)| is_catalog_model_available(agent, p, m))
        })?;
    let fallback = serde_json::json!({ "providerID": pair.0, "id": pair.1 });
    let resolved = super::model_picker::resolve_model_choice(s, agent, &pair.0, &pair.1, &fallback);
    (agent.current.as_ref() != Some(&resolved)).then_some(resolved)
}

fn commit_agent_choice(
    s: &mut State,
    chosen: Option<String>,
    focus_visible: bool,
    tx: &mut Tx,
) -> bool {
    if !tx.key_repeat() {
        s.composer.agent_picker = None;
        s.composer.agent_search = TextEdit::new("");
        if let Some(id) = chosen
            && matches!(s.phase, Phase::Ready | Phase::Streaming)
        {
            let is_child = s
                .agent
                .as_ref()
                .is_some_and(|agent| is_child_session(s, agent));
            let target_model = s
                .agent
                .as_ref()
                .filter(|agent| !agent.model_locked())
                .and_then(|agent| default_model_for_agent(s, agent, &id));
            if let Some(agent) = s.agent.as_mut()
                && !agent.model_locked()
            {
                if is_child {
                    agent.is_child = true;
                }
                agent.choose_agent_with_model(id, target_model);
            }
        }
        tx.focus("composer-agent-selector", focus_visible);
    }
    true
}

pub(super) fn agent_selector_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.key == Key::Tab
        && !(event.mods.alt || event.mods.ctrl || event.mods.cmd || event.mods.logo)
    {
        s.composer.agent_picker = None;
        s.composer.agent_search = TextEdit::new("");
        return false;
    }
    if event.mods != rune::Mods::default() {
        return false;
    }
    if !agent_can_open(s) {
        s.composer.agent_picker = None;
        s.composer.agent_search = TextEdit::new("");
        return false;
    }
    let Some(agent) = s.agent.as_ref() else {
        return false;
    };
    let items = filtered_agents(s, agent, &s.composer.agent_search.text);
    let len = items.len();
    let is_space = matches!(&event.key, Key::Text(ch) if ch == " ");
    match s.composer.agent_picker {
        None => {
            if matches!(event.key, Key::Enter | Key::Down | Key::Up) || is_space {
                if !tx.key_repeat() {
                    let all = selectable_agents(s, agent);
                    let initial = active_agent_index(s, agent, &all);
                    s.composer.thinking_picker = None;
                    s.composer.agent_search = TextEdit::new("");
                    s.composer.agent_picker = Some(initial);
                    if let Some(agent) = s.agent.as_mut() {
                        agent.close_picker();
                        agent.request_agents();
                    }
                    tx.focus("agent-search", true);
                }
                return true;
            }
            false
        }
        Some(active) => {
            if len == 0 {
                if event.key == Key::Escape {
                    if !tx.key_repeat() {
                        close_agent_picker(s, true, true, tx);
                    }
                    return true;
                }
                return false;
            }
            let current = active.min(len - 1);
            match event.key {
                Key::Down => {
                    let next = (current + 1) % len;
                    s.composer.agent_picker = Some(next);
                    tx.scroll_into_view_in(
                        "agent-list",
                        format!("agent-option-{}", items[next].id),
                    );
                    true
                }
                Key::Up => {
                    let next = (current + len - 1) % len;
                    s.composer.agent_picker = Some(next);
                    tx.scroll_into_view_in(
                        "agent-list",
                        format!("agent-option-{}", items[next].id),
                    );
                    true
                }
                Key::Home => {
                    s.composer.agent_picker = Some(0);
                    tx.scroll_into_view_in("agent-list", format!("agent-option-{}", items[0].id));
                    true
                }
                Key::End => {
                    let next = len - 1;
                    s.composer.agent_picker = Some(next);
                    tx.scroll_into_view_in(
                        "agent-list",
                        format!("agent-option-{}", items[next].id),
                    );
                    true
                }
                Key::Escape => {
                    if !tx.key_repeat() {
                        close_agent_picker(s, true, true, tx);
                    }
                    true
                }
                Key::Enter => commit_agent_choice(s, Some(items[current].id.clone()), true, tx),
                _ if is_space => commit_agent_choice(s, Some(items[current].id.clone()), true, tx),
                _ => false,
            }
        }
    }
}

pub(super) fn agent_trigger(
    s: &State,
    agent: &crate::agent::Ui,
    show_prefix: bool,
    compact: bool,
) -> El {
    let scope = s.input_scope.clone();
    let key_scope = scope.clone();
    let (value, primary, prefix) = current_agent_labels(s, agent);
    let help = crate::settings::with_shortcut_label(s, &primary, "open-agent-selector");
    let disabled = !agent_can_open(s);
    let open = s.composer.agent_picker.is_some() && !disabled && !agent.picker;
    theme_composer::selector_trigger_with_keys(
        Selector {
            key: "composer-agent-selector",
            role: "combobox",
            aria_label: primary,
            help: &help,
            prefix: &prefix,
            value: &value,
            show_prefix,
            open,
            disabled,
            weight: 0.85,
            compact,
        },
        screen::action_tx(&scope, |s, tx| {
            if !agent_can_open(s) {
                close_agent_picker(s, false, false, tx);
                return;
            }
            if s.composer.agent_picker.is_some() {
                close_agent_picker(s, false, false, tx);
            } else if let Some(agent) = s.agent.as_ref() {
                let items = selectable_agents(s, agent);
                let initial = active_agent_index(s, agent, &items);
                if let Some(agent) = s.agent.as_mut() {
                    agent.request_agents();
                    agent.close_picker();
                }
                s.composer.thinking_picker = None;
                s.composer.agent_search = TextEdit::new("");
                s.composer.agent_picker = Some(initial);
                tx.focus("agent-search", false);
            }
        }),
        move |s: &mut State, event, tx| {
            s.current_scope(&key_scope) && agent_selector_key(s, event, tx)
        },
    )
}

pub(super) fn agent_overlay(s: &State, layer: &mut Vec<El>) {
    let scope = s.input_scope.clone();
    let Some(highlighted) = s.composer.agent_picker else {
        return;
    };
    if !agent_menu_eligible(s) {
        return;
    }
    let Some(agent) = s.agent.as_ref() else {
        return;
    };
    let items = filtered_agents(s, agent, &s.composer.agent_search.text);
    let (_, label, _) = current_agent_labels(s, agent);
    let current_id = effective_agent_id(s, agent);
    let active = (!items.is_empty()).then(|| highlighted.min(items.len() - 1));
    let mut list = col().key("agent-items").full_width().separate(Space::Xxs);
    for (idx, item) in items.iter().enumerate() {
        let selected = current_id == Some(item.id.as_str());
        let is_highlighted = active == Some(idx);
        let subtitle = (!item.description.trim().is_empty()).then_some(item.description.as_str());
        let badge = item.is_subagent.then(|| t("agentSelector.badge.subagent"));
        let chosen_id = item.id.clone();
        let press_scope = scope.clone();
        let hover_scope = scope.clone();
        list = list.child(model_picker::model_picker_row_with_badge(
            format!("agent-option-{}", item.id),
            &item.name,
            badge,
            subtitle,
            selected,
            is_highlighted,
            false,
            move |s: &mut State, tx| {
                if !s.current_scope(&press_scope) {
                    return;
                }
                commit_agent_choice(s, Some(chosen_id.clone()), false, tx);
            },
            move |s: &mut State, inside, tx| {
                if inside && s.current_scope(&hover_scope) && s.composer.agent_picker.is_some() {
                    s.composer.agent_picker = Some(idx);
                    tx.live_only();
                }
            },
        ));
    }
    if items.is_empty() {
        list = list.child(model_picker::model_picker_empty(t("unifiedPicker.empty")));
    }

    let key_scope = scope.clone();
    let dismiss_scope = scope.clone();
    let key_choices = items;
    let on_key_preview = move |s: &mut State, event: &KeyEvent, tx: &mut Tx| {
        if !s.current_scope(&key_scope) {
            return false;
        }
        let in_search_input =
            tx.focus_within("agent-search") && !tx.focus_within("agent-search-clear");
        let text_mods = !(event.mods.ctrl || event.mods.cmd || event.mods.alt || event.mods.logo);
        if matches!(event.key, Key::Text(_) | Key::Backspace | Key::Delete)
            && text_mods
            && in_search_input
        {
            s.composer.agent_picker = Some(0);
            return false;
        }
        if event.mods != rune::Mods::default() {
            return false;
        }
        match event.key {
            Key::Escape => {
                if !tx.key_repeat() {
                    close_agent_picker(s, true, true, tx);
                }
                true
            }
            Key::Down if !key_choices.is_empty() => {
                let next = s
                    .composer
                    .agent_picker
                    .map_or(0, |cur| (cur + 1) % key_choices.len());
                s.composer.agent_picker = Some(next);
                if let Some(choice) = key_choices.get(next) {
                    tx.scroll_into_view_in("agent-list", format!("agent-option-{}", choice.id));
                }
                true
            }
            Key::Up if !key_choices.is_empty() => {
                let len = key_choices.len();
                let next = s
                    .composer
                    .agent_picker
                    .map_or(len - 1, |cur| (cur + len - 1) % len);
                s.composer.agent_picker = Some(next);
                if let Some(choice) = key_choices.get(next) {
                    tx.scroll_into_view_in("agent-list", format!("agent-option-{}", choice.id));
                }
                true
            }
            Key::Home if !key_choices.is_empty() && !in_search_input => {
                s.composer.agent_picker = Some(0);
                if let Some(choice) = key_choices.first() {
                    tx.scroll_into_view_in("agent-list", format!("agent-option-{}", choice.id));
                }
                true
            }
            Key::End if !key_choices.is_empty() && !in_search_input => {
                let next = key_choices.len() - 1;
                s.composer.agent_picker = Some(next);
                if let Some(choice) = key_choices.get(next) {
                    tx.scroll_into_view_in("agent-list", format!("agent-option-{}", choice.id));
                }
                true
            }
            Key::Enter if !key_choices.is_empty() && in_search_input => {
                let idx = s
                    .composer
                    .agent_picker
                    .map_or(0, |cur| cur.min(key_choices.len() - 1));
                commit_agent_choice(s, Some(key_choices[idx].id.clone()), true, tx)
            }
            _ => false,
        }
    };

    let clear_scope = scope.clone();
    model_picker::agent_picker_popover(
        "composer-agent-selector",
        &label,
        &s.composer.agent_search,
        t("agentSelector.placeholder"),
        t("sessionList.status.clear"),
        screen::edit(&scope, screen::Editor::Agent),
        move |s: &mut State, tx| {
            if s.current_scope(&clear_scope) {
                let initial = s.agent.as_ref().map_or(0, |agent| {
                    let items = selectable_agents(s, agent);
                    active_agent_index(s, agent, &items)
                });
                s.composer.agent_search = TextEdit::new("");
                s.composer.agent_picker = Some(initial);
                tx.focus("agent-search", tx.focus_visible());
            }
        },
        on_key_preview,
        move |s: &mut State, tx| {
            if s.current_scope(&dismiss_scope) {
                close_agent_picker(s, false, false, tx);
            }
        },
        list,
        Some(s.shell.width()),
        layer,
    );
}

pub(crate) fn open_agent_selector(s: &mut State, tx: &mut Tx) {
    if !agent_can_open(s) {
        s.composer.agent_picker = None;
        s.composer.agent_search = TextEdit::new("");
        return;
    }
    if let Some(agent) = s.agent.as_ref() {
        let items = selectable_agents(s, agent);
        let initial = active_agent_index(s, agent, &items);
        if let Some(agent) = s.agent.as_mut() {
            agent.request_agents();
            agent.close_picker();
        }
        s.composer.thinking_picker = None;
        s.composer.agent_search = TextEdit::new("");
        s.composer.agent_picker = Some(initial);
        tx.focus("agent-search", true);
    }
}

pub(crate) fn open_model_selector(s: &mut State, tx: &mut Tx) {
    if !super::model_picker::can_open(s) {
        return;
    }
    s.composer.agent_picker = None;
    s.composer.thinking_picker = None;
    if let Some(agent) = s.agent.as_mut() {
        if !agent.picker {
            agent.toggle_picker();
        }
        s.composer.model_picker_active = None;
        tx.focus("model-search", true);
    }
}

pub(crate) fn open_thinking_selector(s: &mut State, tx: &mut Tx) {
    if !super::view::thinking_can_open(s) {
        s.composer.thinking_picker = None;
        return;
    }
    if let Some(agent) = s.agent.as_ref() {
        let variants = super::view::thinking_variants(agent);
        let initial = super::view::active_variant_index(s, agent, &variants);
        if let Some(agent) = s.agent.as_mut() {
            agent.close_picker();
        }
        s.composer.agent_picker = None;
        s.composer.thinking_picker = Some(initial);
        tx.focus("composer-thinking-selector", true);
    }
}

pub(super) fn resize_handle(s: &State) -> El {
    let scope = s.input_scope.clone();
    let drag_scope = scope.clone();
    let key_scope = scope.clone();
    let disabled = s
        .agent
        .as_ref()
        .is_some_and(|agent| !agent.ids().is_empty() && !agent.dock_collapsed);
    theme_composer::resize_handle(
        t("promptInput.resizeHandle.title"),
        disabled,
        s.composer.resizing,
        move |s: &mut State, gesture: ResizeGesture, saved: &mut f32, _tx: &mut Tx| {
            if !s.current_scope(&drag_scope) {
                return;
            }
            let viewport = s.composer.resize_viewport_height.get().max(240.0);
            match gesture {
                ResizeGesture::Down { .. } => {
                    let measured = s.tool_diff_preferences.composer_bounds.get()[3];
                    let base = if measured.is_finite() && measured >= 44.0 {
                        measured
                    } else {
                        104.0
                    };
                    s.composer.resizing = true;
                    s.composer.resize_start_height = base;
                    *saved = s.composer.height_ratio.unwrap_or(-1.0);
                }
                ResizeGesture::Move { dy } => {
                    if !s.composer.resizing {
                        return;
                    }
                    let target = s.composer.resize_start_height - dy;
                    let (clamped, _) = interruption::clamp_composer_height(target, viewport);
                    s.composer.height_ratio = Some((clamped / viewport).clamp(0.08, 0.60));
                }
                ResizeGesture::Up { cancelled } => {
                    if cancelled {
                        s.composer.height_ratio = (*saved > 0.0).then_some(*saved);
                    }
                    s.composer.resizing = false;
                }
            }
        },
        move |s: &mut State, event: &KeyEvent, _tx: &mut Tx| {
            if !s.current_scope(&key_scope) || event.mods != rune::Mods::default() {
                return false;
            }
            let viewport = s.composer.resize_viewport_height.get().max(240.0);
            let current = s
                .composer
                .height_ratio
                .map(|ratio| (viewport * ratio).round())
                .unwrap_or_else(|| {
                    let measured = s.tool_diff_preferences.composer_bounds.get()[3];
                    if measured.is_finite() && measured >= 44.0 {
                        measured
                    } else {
                        104.0
                    }
                });
            match event.key {
                Key::Up => {
                    let (clamped, _) =
                        interruption::clamp_composer_height(current + 24.0, viewport);
                    s.composer.height_ratio = Some((clamped / viewport).clamp(0.08, 0.60));
                    true
                }
                Key::Down => {
                    let (clamped, _) =
                        interruption::clamp_composer_height(current - 24.0, viewport);
                    s.composer.height_ratio = Some((clamped / viewport).clamp(0.08, 0.60));
                    true
                }
                Key::Home => {
                    s.composer.height_ratio = None;
                    true
                }
                _ => false,
            }
        },
    )
}
