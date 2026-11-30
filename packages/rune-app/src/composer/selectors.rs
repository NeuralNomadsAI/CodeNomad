use crate::{Phase, State, screen, strings::t};
use rune::{El, Key, KeyEvent, Tx};
use rune_theme_codenomad::{
    catalogue,
    composer::{self as theme_composer, ResizeGesture, Selector},
    interruption, kit, layout,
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

pub(super) fn selectable_agents(agent: &crate::agent::Ui) -> Vec<(String, String, String)> {
    let mut out: Vec<(String, String, String)> = agent
        .selectable_agents()
        .into_iter()
        .map(|entry| {
            let label = if entry.name.trim().is_empty() {
                capitalize_first(&entry.id)
            } else {
                entry.name.clone()
            };
            (
                entry.id.clone(),
                label,
                truncate_description(&entry.description),
            )
        })
        .collect();
    if out.is_empty()
        && let Some(current) = agent.current_agent.as_deref()
        && !current.trim().is_empty()
    {
        out.push((current.to_owned(), capitalize_first(current), String::new()));
    }
    out
}

pub(super) fn effective_agent_id(agent: &crate::agent::Ui) -> Option<&str> {
    agent
        .current_agent
        .as_deref()
        .filter(|id| !id.trim().is_empty())
        .or_else(|| {
            agent
                .selectable_agents()
                .into_iter()
                .next()
                .map(|entry| entry.id.as_str())
        })
}

pub(super) fn current_agent_labels(agent: &crate::agent::Ui) -> (String, String, String) {
    let locale = crate::strings::locale();
    let value = effective_agent_id(agent)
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

fn active_agent_index(agent: &crate::agent::Ui, items: &[(String, String, String)]) -> usize {
    let current = effective_agent_id(agent);
    items
        .iter()
        .position(|(id, _, _)| current == Some(id.as_str()))
        .unwrap_or(0)
}

pub(super) fn agent_can_open(s: &State) -> bool {
    !s.composer.shell_mode
        && matches!(s.phase, Phase::Ready | Phase::Streaming)
        && s.agent.as_ref().is_some_and(|agent| {
            !agent.model_locked() && (!selectable_agents(agent).is_empty() || agent.known)
        })
}

pub(super) fn agent_menu_eligible(s: &State) -> bool {
    agent_can_open(s)
        && s.composer.thinking_picker.is_none()
        && s.agent.as_ref().is_some_and(|agent| !agent.picker)
}

fn commit_agent_choice(s: &mut State, chosen: Option<String>, tx: &mut Tx) -> bool {
    if !tx.key_repeat() {
        s.composer.agent_picker = None;
        if let Some(id) = chosen
            && let Some(agent) = s.agent.as_mut()
        {
            agent.choose_agent(id);
        }
        tx.focus("composer-agent-selector", true);
    }
    true
}

pub(super) fn agent_selector_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.key == Key::Tab
        && !(event.mods.alt || event.mods.ctrl || event.mods.cmd || event.mods.logo)
    {
        s.composer.agent_picker = None;
        return false;
    }
    if event.mods != rune::Mods::default() {
        return false;
    }
    if !agent_can_open(s) {
        s.composer.agent_picker = None;
        return false;
    }
    let Some(agent) = s.agent.as_ref() else {
        return false;
    };
    let items = selectable_agents(agent);
    let len = items.len();
    let is_space = matches!(&event.key, Key::Text(ch) if ch == " ");
    match s.composer.agent_picker {
        None => {
            if matches!(event.key, Key::Enter | Key::Down | Key::Up) || is_space {
                if !tx.key_repeat() {
                    let initial = active_agent_index(agent, &items);
                    s.composer.thinking_picker = None;
                    s.composer.agent_picker = Some(initial);
                    if let Some(agent) = s.agent.as_mut() {
                        agent.picker = false;
                        agent.request_agents();
                    }
                }
                return true;
            }
            false
        }
        Some(active) => {
            if len == 0 {
                if event.key == Key::Escape {
                    if !tx.key_repeat() {
                        s.composer.agent_picker = None;
                        tx.focus("composer-agent-selector", true);
                    }
                    return true;
                }
                return false;
            }
            let current = active.min(len - 1);
            match event.key {
                Key::Down => {
                    s.composer.agent_picker = Some((current + 1) % len);
                    true
                }
                Key::Up => {
                    s.composer.agent_picker = Some((current + len - 1) % len);
                    true
                }
                Key::Home => {
                    s.composer.agent_picker = Some(0);
                    true
                }
                Key::End => {
                    s.composer.agent_picker = Some(len - 1);
                    true
                }
                Key::Escape => {
                    if !tx.key_repeat() {
                        s.composer.agent_picker = None;
                        tx.focus("composer-agent-selector", true);
                    }
                    true
                }
                Key::Enter => commit_agent_choice(s, Some(items[current].0.clone()), tx),
                _ if is_space => commit_agent_choice(s, Some(items[current].0.clone()), tx),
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
    let (value, primary, prefix) = current_agent_labels(agent);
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
                s.composer.agent_picker = None;
                return;
            }
            if s.composer.agent_picker.is_some() {
                s.composer.agent_picker = None;
            } else if let Some(agent) = s.agent.as_mut() {
                agent.request_agents();
                let items = selectable_agents(agent);
                let initial = active_agent_index(agent, &items);
                agent.picker = false;
                s.composer.thinking_picker = None;
                s.composer.agent_picker = Some(initial);
                tx.focus("composer-agent-selector", false);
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
    let items = selectable_agents(agent);
    if items.is_empty() {
        return;
    }
    let (_, label, _) = current_agent_labels(agent);
    let active = Some(highlighted.min(items.len() - 1));
    let active_scope = scope.clone();
    let choose_scope = scope.clone();
    theme_composer::agent_menu("composer-agent-selector", &label, active, items)
        .on_close(screen::action(&scope, |s| {
            s.composer.agent_picker = None;
        }))
        .on_active(move |s: &mut State, index| {
            if s.current_scope(&active_scope) && s.composer.agent_picker.is_some() {
                s.composer.agent_picker = Some(index);
            }
        })
        .on_choose(move |s: &mut State, id, tx| {
            if !s.current_scope(&choose_scope) {
                return;
            }
            s.composer.agent_picker = None;
            if !matches!(s.phase, Phase::Ready | Phase::Streaming) {
                return;
            }
            if let Some(agent) = s.agent.as_mut()
                && !agent.model_locked()
            {
                agent.choose_agent(id.to_owned());
            }
            tx.focus("composer-agent-selector", false);
        })
        .build(&kit(layout::dark()), layer);
}

pub(crate) fn open_agent_selector(s: &mut State, tx: &mut Tx) {
    if !agent_can_open(s) {
        s.composer.agent_picker = None;
        return;
    }
    if let Some(agent) = s.agent.as_mut() {
        agent.request_agents();
        let items = selectable_agents(agent);
        let initial = active_agent_index(agent, &items);
        agent.picker = false;
        s.composer.thinking_picker = None;
        s.composer.agent_picker = Some(initial);
        tx.focus("composer-agent-selector", true);
    }
}

pub(crate) fn open_model_selector(s: &mut State, tx: &mut Tx) {
    s.composer.agent_picker = None;
    s.composer.thinking_picker = None;
    if let Some(agent) = s.agent.as_mut()
        && !agent.busy
    {
        if !agent.picker {
            agent.toggle_picker();
        }
        s.composer.model_picker_active = Some(0);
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
            agent.picker = false;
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
        .is_some_and(|agent| !agent.ids().is_empty());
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
