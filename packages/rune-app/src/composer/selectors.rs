use super::pre_session::{SelectorSource, selector_source};
use crate::{Phase, State, model_picker::picker_step, screen, strings::t};
use rune::{El, Key, KeyEvent, Tx, col, edit::TextEdit};
use rune_theme_codenomad::{
    Space, catalogue,
    composer::{self as theme_composer, Selector, model_picker},
    interruption,
    layout::Layout,
    shell::{Resize, SplitDragOutcome},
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

pub(super) fn selectable_agents(source: SelectorSource<'_>) -> Vec<SelectableAgent> {
    let mut out: Vec<SelectableAgent> = source
        .selectable_agents()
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
        && let Some(current) = source.current_agent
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

pub(super) fn effective_agent_id<'a>(source: SelectorSource<'a>) -> Option<&'a str> {
    source
        .current_agent
        .filter(|id| !id.trim().is_empty())
        .map(|value| codenomad_client::prompt_catalogue::resolve_agent_id(source.agents, value))
        .or_else(|| {
            source
                .selectable_agents()
                .into_iter()
                .next()
                .map(|entry| entry.id.as_str())
        })
}

pub(super) fn current_agent_labels(source: SelectorSource<'_>) -> (String, String, String) {
    let locale = crate::strings::locale();
    let value = effective_agent_id(source)
        .and_then(|id| {
            source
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

fn highlight_agent(s: &mut State, index: usize, id: Option<&str>) {
    s.composer.agent_picker = Some(index);
    s.composer.agent_picker_id = id.map(str::to_owned);
}

fn highlighted_agent(s: &State, items: &[SelectableAgent]) -> Option<usize> {
    let index = s.composer.agent_picker?;
    let last = items.len().checked_sub(1)?;
    Some(
        s.composer
            .agent_picker_id
            .as_ref()
            .and_then(|id| items.iter().position(|item| item.id == *id))
            .unwrap_or(index.min(last)),
    )
}

fn reset_agent_search(s: &mut State) {
    s.composer.agent_search = TextEdit::new("");
    let Some(source) = selector_source(s) else {
        return;
    };
    let items = selectable_agents(source);
    let current = effective_agent_id(source);
    let index = items
        .iter()
        .position(|item| current == Some(item.id.as_str()))
        .unwrap_or(0);
    let id = items.get(index).map(|item| item.id.clone());
    highlight_agent(s, index, id.as_deref());
}

fn has_selectable_agent(source: SelectorSource<'_>) -> bool {
    if source.current_agent.is_some_and(|id| !id.trim().is_empty()) {
        return true;
    }
    let current = source
        .current_agent
        .map(|value| codenomad_client::prompt_catalogue::resolve_agent_id(source.agents, value));
    source
        .agents
        .iter()
        .any(|entry| source.is_child || entry.primary || current == Some(entry.id.as_str()))
}

pub(super) fn agent_can_open(s: &State) -> bool {
    if let Some(agent) = s.agent.as_ref() {
        let source = SelectorSource::from_agent(agent, s.active_is_child(Some(agent)));
        return matches!(s.phase, Phase::Ready | Phase::Streaming)
            && !agent.model_locked()
            && (agent.known || has_selectable_agent(source));
    }
    s.composer.pre_session.can_open(s)
}

pub(super) fn agent_menu_eligible(s: &State) -> bool {
    agent_can_open(s) && s.composer.thinking_picker.is_none() && !super::model_picker::is_open(s)
}

fn filtered_agents(source: SelectorSource<'_>, query: &str) -> Vec<SelectableAgent> {
    let q = query.trim().to_lowercase();
    let all = selectable_agents(source);
    if q.is_empty() {
        return all;
    }
    all.into_iter()
        .filter(|item| {
            codenomad_client::contains_lowercased(&item.id, &q)
                || codenomad_client::contains_lowercased(&item.name, &q)
                || codenomad_client::contains_lowercased(&item.description, &q)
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

fn is_catalog_model_available(
    source: SelectorSource<'_>,
    provider_id: &str,
    model_id: &str,
) -> bool {
    !provider_id.is_empty()
        && !model_id.is_empty()
        && (source.models.is_empty()
            || source.models.iter().any(|m| {
                crate::model_picker::ref_pair(&m.reference) == Some((provider_id, model_id))
            }))
}

fn default_model_for_agent(
    s: &State,
    source: SelectorSource<'_>,
    agent_id: &str,
) -> Option<serde_json::Value> {
    let pair = source
        .agents
        .iter()
        .find(|entry| entry.id == agent_id)
        .and_then(|entry| entry.model.clone())
        .filter(|(p, m)| is_catalog_model_available(source, p, m))
        .or_else(|| {
            super::recall::agent_model_selection(s, agent_id)
                .filter(|(p, m)| is_catalog_model_available(source, p, m))
        })
        .or_else(|| {
            crate::settings::recent_models(s)
                .into_iter()
                .find(|(p, m)| is_catalog_model_available(source, p, m))
        })?;
    let fallback = serde_json::json!({ "providerID": pair.0, "id": pair.1 });
    let resolved = super::model_picker::resolve_model_choice(source, &pair.0, &pair.1, &fallback);
    (source.current != Some(&resolved)).then_some(resolved)
}

fn commit_agent_choice(
    s: &mut State,
    chosen: Option<String>,
    focus_visible: bool,
    tx: &mut Tx,
) -> bool {
    // While locked, or before the list is read again, the menu stays and nothing is chosen.
    let unread = s
        .agent
        .as_ref()
        .is_some_and(crate::agent::Ui::agents_unread);
    if !tx.key_repeat() && agent_can_open(s) && !unread {
        s.composer.agent_picker = None;
        s.composer.agent_search = TextEdit::new("");
        if let Some(id) = chosen {
            let is_child = s.active_is_child(s.agent.as_ref());
            let target_model =
                selector_source(s).and_then(|source| default_model_for_agent(s, source, &id));
            if let Some(agent) = s.agent.as_mut() {
                if is_child {
                    agent.is_child = true;
                }
                agent.choose_agent_with_model(id, target_model);
            } else if s.no_session_composer_active() {
                s.composer.pre_session.choose_agent(id, target_model);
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
    if s.composer.agent_picker.is_none() && !agent_can_open(s) {
        return false;
    }
    let is_space = matches!(&event.key, Key::Text(ch) if ch == " ");
    if s.composer.agent_picker.is_none() {
        if matches!(event.key, Key::Enter | Key::Down | Key::Up) || is_space {
            if !tx.key_repeat() {
                open_agent_selector(s, tx);
            }
            return true;
        }
        return false;
    }
    let Some(source) = selector_source(s) else {
        return false;
    };
    let items = filtered_agents(source, &s.composer.agent_search.text);
    let commit = event.key == Key::Enter || is_space;
    agent_list_key(s, &items, &event.key, false, commit, tx)
}

fn agent_list_key(
    s: &mut State,
    items: &[SelectableAgent],
    key: &Key,
    in_search: bool,
    commit: bool,
    tx: &mut Tx,
) -> bool {
    if *key == Key::Escape {
        if !tx.key_repeat() {
            close_agent_picker(s, true, true, tx);
        }
        return true;
    }
    let Some(current) = highlighted_agent(s, items) else {
        return false;
    };
    if let Some(next) = picker_step(key, current, items.len(), in_search) {
        let id = &items[next].id;
        highlight_agent(s, next, Some(id));
        tx.scroll_into_view_in("agent-list", format!("agent-option-{id}"));
        return true;
    }
    commit && commit_agent_choice(s, Some(items[current].id.clone()), true, tx)
}

pub(super) fn agent_trigger(
    s: &State,
    source: SelectorSource<'_>,
    show_prefix: bool,
    compact: bool,
) -> El {
    let scope = s.input_scope.clone();
    let key_scope = scope.clone();
    let (value, primary, prefix) = current_agent_labels(source);
    let help = crate::settings::with_shortcut_label(s, &primary, "open-agent-selector");
    let disabled = !agent_can_open(s);
    let open = s.composer.agent_picker.is_some() && !disabled && !source.picker_open;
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
            if s.composer.agent_picker.is_some() || !agent_can_open(s) {
                close_agent_picker(s, false, false, tx);
            } else {
                open_agent_picker(s, false, tx);
            }
        }),
        move |s: &mut State, event, tx| {
            s.current_scope(&key_scope) && agent_selector_key(s, event, tx)
        },
    )
}

pub(super) fn agent_overlay(s: &State, layer: &mut Vec<El>) {
    let scope = s.input_scope.clone();
    // An open menu stays through a reconnection: only the trigger waits for the conversation.
    if s.composer.agent_picker.is_none() || s.composer.thinking_picker.is_some() {
        return;
    }
    let Some(source) = selector_source(s).filter(|source| !source.picker_open) else {
        return;
    };
    let items = filtered_agents(source, &s.composer.agent_search.text);
    let (_, label, _) = current_agent_labels(source);
    let current_id = effective_agent_id(source);
    let active = highlighted_agent(s, &items);
    let active_descendant = active
        .and_then(|idx| items.get(idx))
        .map(|item| format!("agent-option-{}", item.id));
    let mut list = col().key("agent-items").full_width().separate(Space::Xxs);
    for (idx, item) in items.iter().enumerate() {
        let selected = current_id == Some(item.id.as_str());
        let is_highlighted = active == Some(idx);
        let subtitle = (!item.description.trim().is_empty()).then_some(item.description.as_str());
        let badge = item.is_subagent.then(|| t("agentSelector.badge.subagent"));
        let chosen_id = item.id.clone();
        let hover_id = item.id.clone();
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
                    highlight_agent(s, idx, Some(&hover_id));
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
            highlight_agent(s, 0, None);
            return false;
        }
        if event.mods != rune::Mods::default() {
            return false;
        }
        agent_list_key(
            s,
            &key_choices,
            &event.key,
            in_search_input,
            in_search_input && event.key == Key::Enter,
            tx,
        )
    };

    let clear_scope = scope.clone();
    model_picker::agent_picker_popover(
        "composer-agent-selector",
        &label,
        &s.composer.agent_search,
        t("agentSelector.placeholder"),
        t("sessionList.status.clear"),
        active_descendant,
        screen::edit(&scope, screen::Editor::Agent),
        move |s: &mut State, tx| {
            if s.current_scope(&clear_scope) {
                reset_agent_search(s);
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
    open_agent_picker(s, true, tx);
}

fn open_agent_picker(s: &mut State, focus_visible: bool, tx: &mut Tx) {
    reset_agent_search(s);
    if let Some(agent) = s.agent.as_mut() {
        agent.request_agents();
        agent.close_picker();
        s.composer.thinking_picker = None;
        tx.focus("agent-search", focus_visible);
    } else if s.no_session_composer_active() {
        let wake = s.wake.clone();
        s.composer.pre_session.request_agents(wake);
        s.composer.pre_session.close_picker();
        s.composer.thinking_picker = None;
        tx.focus("agent-search", focus_visible);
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
    } else if s.no_session_composer_active() {
        let wake = s.wake.clone();
        if !s.composer.pre_session.picker {
            s.composer.pre_session.open_picker(wake);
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
    if let Some(source) = selector_source(s) {
        let variants = super::view::thinking_variants(source);
        let initial = super::view::active_variant_index(source, &variants);
        if let Some(agent) = s.agent.as_mut() {
            agent.close_picker();
            agent.ensure_models_catalog();
        } else if s.no_session_composer_active() {
            let wake = s.wake.clone();
            s.composer.pre_session.close_picker();
            s.composer.pre_session.ensure_models_catalog(wake);
        }
        s.composer.agent_picker = None;
        s.composer.thinking_picker = Some(initial);
        tx.focus("composer-thinking-selector", true);
    }
}

pub(super) fn resize_handle(s: &State) -> El {
    let scope = s.input_scope.clone();
    let disabled = s
        .agent
        .as_ref()
        .is_some_and(|agent| !agent.ids().is_empty() && !agent.dock_collapsed);
    let viewport = s.composer.resize_viewport_height.get().max(240.0);
    let (min_h, max_h) = interruption::composer_height_bounds(viewport);
    let current = s
        .composer
        .height_ratio
        .map(|ratio| (viewport * ratio).round().clamp(min_h, max_h))
        .unwrap_or_else(|| {
            interruption::default_composer_height(
                s.tool_diff_preferences.composer_bounds.get()[3],
                viewport,
            )
        });
    theme_composer::resize_handle(
        t("promptInput.resizeHandle.title"),
        disabled,
        s.composer.resize_drag.is_active(),
        current,
        min_h,
        max_h,
        move |s: &mut State, event: Resize, tx: &mut Tx| {
            if !s.current_scope(&scope) {
                return;
            }
            let viewport = s.composer.resize_viewport_height.get().max(240.0);
            let (min_h, max_h) = interruption::composer_height_bounds(viewport);
            match event {
                Resize::Start { clicks } => {
                    let base = interruption::default_composer_height(
                        s.tool_diff_preferences.composer_bounds.get()[3],
                        viewport,
                    );
                    if s.composer.resize_drag.start(base, min_h, max_h, clicks) {
                        s.composer.resize_restore_ratio = s.composer.height_ratio;
                    }
                }
                Resize::Move { travel, .. } => {
                    if let Some(target) = s.composer.resize_drag.move_by(travel) {
                        let (clamped, _) = interruption::clamp_composer_height(target, viewport);
                        s.composer.height_ratio =
                            Some(interruption::composer_height_ratio(clamped, viewport));
                        tx.instant();
                    }
                }
                Resize::End { cancelled } => {
                    if let Some(outcome) = s.composer.resize_drag.end(cancelled) {
                        if matches!(outcome, SplitDragOutcome::Cancelled { .. }) {
                            s.composer.height_ratio = s.composer.resize_restore_ratio;
                        }
                        s.composer.resize_restore_ratio = None;
                        tx.instant();
                    }
                }
                Resize::Set(target) => {
                    let (clamped, _) = interruption::clamp_composer_height(target, viewport);
                    s.composer.height_ratio =
                        Some(interruption::composer_height_ratio(clamped, viewport));
                    tx.instant();
                }
                Resize::Reset => {
                    s.composer.resize_drag.cancel();
                    s.composer.resize_restore_ratio = None;
                    s.composer.height_ratio = None;
                    tx.instant();
                }
            }
        },
    )
}
