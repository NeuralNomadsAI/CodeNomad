use crate::{Phase, State, screen, strings::t};
use rune::{El, Key, KeyEvent, Tx, col};
use rune_theme_codenomad::{
    Space, catalogue,
    composer::{self as theme_composer, Selector, model_picker},
    layout::Layout,
};
use std::rc::Rc;

fn base_model_key(reference: &serde_json::Value) -> Option<(&str, &str)> {
    Some((
        reference.get("providerID")?.as_str()?,
        reference.get("id")?.as_str()?,
    ))
}

fn model_variant(reference: &serde_json::Value) -> Option<&str> {
    reference
        .get("variant")
        .and_then(|value| value.as_str())
        .filter(|value| !value.is_empty())
}

fn short_model_name(label: &str) -> &str {
    let mut parts = label.split(" · ");
    let first = parts.next().unwrap_or(label);
    match (parts.next(), parts.next()) {
        (Some(name), _) if !name.is_empty() => name,
        _ => first,
    }
}

pub(in crate::composer) fn thinking_variants(
    agent: &crate::agent::Ui,
) -> Vec<(Option<String>, String, Option<serde_json::Value>)> {
    let mut default_entry: Option<(Option<String>, String, Option<serde_json::Value>)> = None;
    let mut named: Vec<(Option<String>, String, Option<serde_json::Value>)> = Vec::new();
    if let Some((provider_id, model_id)) = agent.current.as_ref().and_then(base_model_key) {
        for model in &agent.models {
            if base_model_key(&model.reference) != Some((provider_id, model_id)) {
                continue;
            }
            match model_variant(&model.reference) {
                None => {
                    if default_entry.is_none() {
                        default_entry = Some((
                            None,
                            t("thinkingSelector.variant.default").to_owned(),
                            Some(model.reference.clone()),
                        ));
                    }
                }
                Some(variant) => {
                    if !named
                        .iter()
                        .any(|(existing, _, _)| existing.as_deref() == Some(variant))
                    {
                        named.push((
                            Some(variant.to_owned()),
                            variant.to_owned(),
                            Some(model.reference.clone()),
                        ));
                    }
                }
            }
        }
    }
    let mut out = Vec::with_capacity(named.len() + 1);
    out.push(
        default_entry
            .unwrap_or_else(|| (None, t("thinkingSelector.variant.default").to_owned(), None)),
    );
    out.extend(named);
    out
}

pub(in crate::composer) fn active_variant_index(
    agent: &crate::agent::Ui,
    variants: &[(Option<String>, String, Option<serde_json::Value>)],
) -> usize {
    let current = agent.current.as_ref().and_then(model_variant);
    variants
        .iter()
        .position(|(variant, _, _)| variant.as_deref() == current)
        .unwrap_or(0)
}

pub(crate) fn can_open_thinking_selector(s: &State) -> bool {
    thinking_can_open(s)
}

pub(in crate::composer) fn thinking_can_open(s: &State) -> bool {
    matches!(s.phase, Phase::Ready | Phase::Streaming)
        && s.agent.as_ref().is_some_and(|agent| !agent.model_locked())
}

pub(in crate::composer) fn thinking_menu_eligible(s: &State) -> bool {
    thinking_can_open(s)
        && s.composer.agent_picker.is_none()
        && s.agent.as_ref().is_some_and(|agent| !agent.picker)
}

fn thinking_selector_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.mods != rune::Mods::default() {
        return false;
    }
    if s.composer.thinking_picker.is_none() && !thinking_can_open(s) {
        return false;
    }
    let Some(agent) = s.agent.as_ref() else {
        return false;
    };
    let variants = thinking_variants(agent);
    let len = variants.len();
    let is_space = matches!(&event.key, Key::Text(ch) if ch == " ");
    match s.composer.thinking_picker {
        None => {
            if matches!(event.key, Key::Enter | Key::Down | Key::Up) || is_space {
                if !tx.key_repeat() {
                    let initial = active_variant_index(agent, &variants);
                    s.composer.agent_picker = None;
                    s.composer.thinking_picker = Some(initial);
                    if let Some(agent) = s.agent.as_mut() {
                        agent.close_picker();
                        agent.ensure_models_catalog();
                    }
                }
                return true;
            }
            false
        }
        Some(active) => {
            let current = active.min(len - 1);
            match event.key {
                Key::Down | Key::Up | Key::Home | Key::End => {
                    let next = match event.key {
                        Key::Down => (current + 1) % len,
                        Key::Up => (current + len - 1) % len,
                        Key::Home => 0,
                        _ => len - 1,
                    };
                    s.composer.thinking_picker = Some(next);
                    tx.scroll_into_view_in("thinking-list", format!("thinking-option-{next}"));
                    true
                }
                Key::Escape => {
                    if !tx.key_repeat() {
                        s.composer.thinking_picker = None;
                        tx.focus("composer-thinking-selector", true);
                    }
                    true
                }
                Key::Enter => commit_thinking_variant(s, variants[current].2.clone(), tx),
                _ if is_space => commit_thinking_variant(s, variants[current].2.clone(), tx),
                _ => false,
            }
        }
    }
}

fn apply_thinking(s: &mut State, chosen_ref: Option<serde_json::Value>) {
    if let Some(reference) = chosen_ref
        && let Some(agent) = s.agent.as_mut()
    {
        agent.choose_model(reference);
    }
}

fn commit_thinking_variant(s: &mut State, chosen: Option<serde_json::Value>, tx: &mut Tx) -> bool {
    // While locked, the menu stays and nothing is chosen.
    if !tx.key_repeat() && thinking_can_open(s) {
        s.composer.thinking_picker = None;
        apply_thinking(s, chosen);
        tx.focus("composer-thinking-selector", true);
    }
    true
}

fn current_model_labels(agent: &crate::agent::Ui) -> (String, String, String) {
    let locale = crate::strings::locale();
    let current = agent.current.as_ref();
    let matched = current.and_then(|cur| {
        agent
            .models
            .iter()
            .find(|model| &model.reference == cur)
            .or_else(|| {
                let key = base_model_key(cur)?;
                agent
                    .models
                    .iter()
                    .find(|model| base_model_key(&model.reference) == Some(key))
            })
    });
    let value = matched
        .map(|model| short_model_name(&model.label).to_owned())
        .or_else(|| {
            current
                .and_then(|cur| cur.get("id"))
                .and_then(|id| id.as_str())
                .filter(|id| !id.is_empty())
                .map(|id| {
                    if agent.models.is_empty() {
                        id.to_owned()
                    } else {
                        catalogue::format(
                            locale,
                            "modelSelector.unavailableModel",
                            &[("model", id)],
                        )
                    }
                })
        })
        .unwrap_or_else(|| t("modelSelector.none").to_owned());
    let primary = catalogue::format(
        locale,
        "modelSelector.trigger.primary",
        &[("model", value.as_str())],
    );
    let aria = match current.and_then(base_model_key) {
        Some((provider, id)) if !provider.is_empty() && !id.is_empty() => {
            let provider_name = agent
                .provider_names
                .get(provider)
                .map(String::as_str)
                .or_else(|| {
                    matched
                        .and_then(|model| model.label.split(" · ").next())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                })
                .unwrap_or(provider);
            let full_id = format!("{provider}/{id}");
            catalogue::format(
                locale,
                "modelSelector.trigger.ariaLabel",
                &[
                    ("model", value.as_str()),
                    ("provider", provider_name),
                    ("id", full_id.as_str()),
                ],
            )
        }
        _ => primary.clone(),
    };
    (value, aria, primary)
}

pub(super) fn model_trigger(
    s: &State,
    agent: &crate::agent::Ui,
    scope: &Rc<()>,
    locale: &'static str,
    show_prefix: bool,
    compact: bool,
) -> El {
    let (model_value, model_aria, _) = current_model_labels(agent);
    let model_prefix = super::super::selectors::prefix_from_template(
        locale,
        "modelSelector.trigger.primary",
        "model",
    );
    let model_help = crate::settings::with_shortcut_label(s, &model_aria, "focus-model");
    theme_composer::selector_trigger(
        Selector {
            key: "composer-model-selector",
            role: "button",
            aria_label: model_aria,
            help: &model_help,
            prefix: &model_prefix,
            value: &model_value,
            show_prefix,
            open: agent.picker,
            disabled: !super::super::model_picker::can_open(s),
            weight: 1.35,
            compact,
        },
        screen::action_tx(scope, |s, tx| {
            if !super::super::model_picker::can_open(s) {
                return;
            }
            s.composer.agent_picker = None;
            s.composer.thinking_picker = None;
            if let Some(agent) = s.agent.as_mut() {
                agent.toggle_picker();
                if agent.picker {
                    s.composer.model_picker_active = None;
                    tx.focus("model-search", false);
                } else {
                    s.composer.model_picker_active = None;
                    tx.focus("composer-model-selector", false);
                }
            }
        }),
    )
}

pub(super) fn thinking_trigger(
    s: &State,
    agent: &crate::agent::Ui,
    scope: &Rc<()>,
    locale: &'static str,
    show_prefix: bool,
    compact: bool,
) -> El {
    let active_variant = agent
        .current
        .as_ref()
        .and_then(model_variant)
        .unwrap_or(t("thinkingSelector.variant.default"));
    let thinking_full = catalogue::format(
        locale,
        "thinkingSelector.label",
        &[("variant", active_variant)],
    );
    let thinking_prefix =
        super::super::selectors::prefix_from_template(locale, "thinkingSelector.label", "variant");
    let thinking_help = crate::settings::with_shortcut_label(s, &thinking_full, "focus-variant");
    let thinking_disabled = !thinking_can_open(s);
    let thinking_open = s.composer.thinking_picker.is_some() && !thinking_disabled && !agent.picker;
    let key_scope = Rc::clone(scope);
    let focus_scope = Rc::clone(scope);
    theme_composer::selector_trigger_with_keys(
        Selector {
            key: "composer-thinking-selector",
            role: "combobox",
            aria_label: thinking_full,
            help: &thinking_help,
            prefix: &thinking_prefix,
            value: active_variant,
            show_prefix,
            open: thinking_open,
            disabled: thinking_disabled,
            weight: 1.0,
            compact,
        },
        screen::action_tx(scope, |s, tx| {
            if !thinking_can_open(s) {
                s.composer.thinking_picker = None;
                return;
            }
            if s.composer.thinking_picker.is_some() {
                s.composer.thinking_picker = None;
            } else if let Some(agent) = s.agent.as_ref() {
                let variants = thinking_variants(agent);
                let initial = active_variant_index(agent, &variants);
                if let Some(agent) = s.agent.as_mut() {
                    agent.close_picker();
                    agent.ensure_models_catalog();
                }
                s.composer.agent_picker = None;
                s.composer.thinking_picker = Some(initial);
                tx.focus("composer-thinking-selector", false);
            }
        }),
        move |s: &mut State, event, tx| {
            s.current_scope(&key_scope) && thinking_selector_key(s, event, tx)
        },
    )
    .on_focus_change(move |s: &mut State, focused, tx| {
        if !focused
            && s.current_scope(&focus_scope)
            && s.composer.thinking_picker.is_some()
            && !tx.focus_within("composer-thinking-menu")
        {
            s.composer.thinking_picker = None;
        } else {
            tx.live_only();
        }
    })
}

pub(super) fn thinking_overlay(s: &State, scope: &Rc<()>, layer: &mut Vec<El>) {
    if let Some(highlighted) = s.composer.thinking_picker
        && thinking_menu_eligible(s)
        && let Some(agent) = s.agent.as_ref()
    {
        let variants = thinking_variants(agent);
        let locale = crate::strings::locale();
        let current_variant = agent.current.as_ref().and_then(model_variant);
        let active = (!variants.is_empty()).then(|| highlighted.min(variants.len() - 1));
        let label = catalogue::format(
            locale,
            "thinkingSelector.label",
            &[(
                "variant",
                current_variant.unwrap_or(t("thinkingSelector.variant.default")),
            )],
        );
        let mut list = col()
            .key("thinking-items")
            .full_width()
            .separate(Space::Xxs);
        for (index, (variant, name, reference)) in variants.iter().enumerate() {
            let selected = variant.as_deref() == current_variant;
            let is_highlighted = active == Some(index);
            let chosen_ref = reference.clone();
            let press_scope = Rc::clone(scope);
            let hover_scope = Rc::clone(scope);
            list = list.child(
                model_picker::model_picker_row(
                    format!("thinking-option-{index}"),
                    name,
                    None,
                    selected,
                    is_highlighted,
                    false,
                    move |s: &mut State, tx| {
                        if !s.current_scope(&press_scope) || !thinking_can_open(s) {
                            return;
                        }
                        s.composer.thinking_picker = None;
                        apply_thinking(s, chosen_ref.clone());
                        tx.focus("composer-thinking-selector", false);
                    },
                    move |s: &mut State, inside, tx| {
                        if inside
                            && s.current_scope(&hover_scope)
                            && s.composer.thinking_picker.is_some()
                        {
                            s.composer.thinking_picker = Some(index);
                            tx.live_only();
                        }
                    },
                )
                .tab_index(-1),
            );
        }
        let key_scope = Rc::clone(scope);
        let dismiss_scope = Rc::clone(scope);
        model_picker::thinking_picker_popover(
            "composer-thinking-selector",
            &label,
            move |s: &mut State, event, tx| {
                s.current_scope(&key_scope) && thinking_selector_key(s, event, tx)
            },
            move |s: &mut State, tx| {
                if s.current_scope(&dismiss_scope) && s.composer.thinking_picker.is_some() {
                    s.composer.thinking_picker = None;
                } else {
                    tx.live_only();
                }
            },
            list,
            Some(s.shell.width()),
            layer,
        );
    }
}
