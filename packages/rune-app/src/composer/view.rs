pub(super) use super::selectors::agent_menu_eligible;
pub(crate) use super::selectors::{
    open_agent_selector, open_model_selector, open_thinking_selector,
};

pub(crate) fn can_open_model_selector(s: &State) -> bool {
    super::model_picker::can_open(s)
}

pub(crate) fn can_open_agent_selector(s: &State) -> bool {
    super::selectors::agent_can_open(s)
}
use super::{
    can_send,
    picker::{Item, item_key},
    send,
};
#[cfg(not(target_arch = "wasm32"))]
use crate::platform;
use crate::{Phase, State, screen, strings::t};
use codenomad_client::files::EntryKind;
use rune::{El, Key, KeyEvent, Tx, col};
use rune_theme_codenomad::{
    Space, attachment, catalogue,
    composer::{self as theme_composer, Selector, model_picker, prompt_picker},
    form_controls,
    git_panel::{self, ButtonLook},
    layout::{self, Layout},
    timeline::icons as timeline_icons,
    workspace_tree::{self, icons as tree_icons},
};
use std::rc::Rc;

type Action = Rc<dyn Fn(&mut State, &mut Tx)>;

fn enter_activate(action: Action) -> impl Fn(&mut State, &KeyEvent, &mut Tx) -> bool + 'static {
    move |s, event, tx| {
        if event.key != Key::Enter || event.mods != rune::Mods::default() {
            return false;
        }
        if !tx.key_repeat() {
            action(s, tx);
        }
        true
    }
}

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

pub(super) fn thinking_variants(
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

fn desired_thinking_variant(s: &State, agent: &crate::agent::Ui) -> Option<String> {
    let (provider_id, model_id) = agent.current.as_ref().and_then(base_model_key)?;
    if crate::settings::state_loaded(s)
        && let Some(saved) = crate::settings::model_thinking_selection(s, provider_id, model_id)
    {
        if saved.is_empty() {
            return None;
        }
        let valid = agent.models.iter().any(|model| {
            base_model_key(&model.reference) == Some((provider_id, model_id))
                && model_variant(&model.reference) == Some(saved.as_str())
        });
        if valid {
            return Some(saved);
        }
    }
    effective_thinking_variant(agent)
}

fn effective_thinking_variant(agent: &crate::agent::Ui) -> Option<String> {
    agent
        .current
        .as_ref()
        .and_then(model_variant)
        .map(str::to_owned)
}

pub(crate) fn awaiting_inherited_thinking(s: &State) -> bool {
    let Some(agent) = s.agent.as_ref().filter(|a| !a.session_id().is_empty()) else {
        return false;
    };
    if crate::settings::loading_initial_state(s) {
        return true;
    }
    let Some(reference) = agent.current.as_ref() else {
        return false;
    };
    let Some((provider, model)) = base_model_key(reference) else {
        return false;
    };
    let Some(saved) = crate::settings::model_thinking_selection(s, provider, model) else {
        return false;
    };
    if model_variant(reference).unwrap_or_default() == saved {
        return false;
    }
    agent.thinking_read_pending()
        || (s.stream_offline
            && desired_thinking_variant(s, agent).as_deref() != model_variant(reference))
}

pub(crate) fn sync_remembered_thinking(s: &mut State) -> bool {
    if !crate::settings::state_loaded(s) || !matches!(s.phase, Phase::Ready | Phase::Streaming) {
        return false;
    }
    let desired = {
        let Some(agent) = s.agent.as_ref() else {
            return false;
        };
        if !agent.known || !agent.online || agent.busy || agent.model_locked() {
            return false;
        }
        let Some((provider_id, model_id)) = agent.current.as_ref().and_then(base_model_key) else {
            return false;
        };
        let session_variant = agent.current.as_ref().and_then(model_variant);
        let desired_variant = desired_thinking_variant(s, agent);
        if session_variant == desired_variant.as_deref() {
            None
        } else {
            let retry = agent
                .synced_thinking
                .as_ref()
                .filter(|(p, m, v, _)| p == provider_id && m == model_id && *v == desired_variant);
            if retry.is_some_and(|(_, _, _, retried)| *retried) {
                return false;
            }
            let sync_key = (
                provider_id.to_owned(),
                model_id.to_owned(),
                desired_variant.clone(),
                retry.is_some(),
            );
            let target = agent
                .models
                .iter()
                .find(|model| {
                    base_model_key(&model.reference) == Some((provider_id, model_id))
                        && model_variant(&model.reference) == desired_variant.as_deref()
                })
                .map(|model| model.reference.clone());
            target.map(|reference| (sync_key, reference))
        }
    };
    let Some(agent) = s.agent.as_mut() else {
        return false;
    };
    match desired {
        Some((sync_key, reference)) => {
            agent.choose_model(reference);
            agent.synced_thinking = Some(sync_key);
            true
        }
        None => {
            agent.synced_thinking = None;
            false
        }
    }
}

pub(super) fn active_variant_index(
    _s: &State,
    agent: &crate::agent::Ui,
    variants: &[(Option<String>, String, Option<serde_json::Value>)],
) -> usize {
    let current = effective_thinking_variant(agent);
    variants
        .iter()
        .position(|(variant, _, _)| variant.as_deref() == current.as_deref())
        .unwrap_or(0)
}

pub(crate) fn can_open_thinking_selector(s: &State) -> bool {
    thinking_can_open(s)
}

pub(super) fn thinking_can_open(s: &State) -> bool {
    matches!(s.phase, Phase::Ready | Phase::Streaming)
        && s.agent.as_ref().is_some_and(|agent| !agent.model_locked())
}

pub(super) fn thinking_menu_eligible(s: &State) -> bool {
    thinking_can_open(s)
        && s.composer.agent_picker.is_none()
        && s.agent.as_ref().is_some_and(|agent| !agent.picker)
}

fn thinking_selector_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.key == Key::Tab
        && !(event.mods.alt || event.mods.ctrl || event.mods.cmd || event.mods.logo)
    {
        s.composer.thinking_picker = None;
        return false;
    }
    if event.mods != rune::Mods::default() {
        return false;
    }
    if !thinking_can_open(s) {
        s.composer.thinking_picker = None;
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
                    let initial = active_variant_index(s, agent, &variants);
                    s.composer.agent_picker = None;
                    s.composer.thinking_picker = Some(initial);
                    if let Some(agent) = s.agent.as_mut() {
                        agent.close_picker();
                    }
                }
                return true;
            }
            false
        }
        Some(active) => {
            let current = active.min(len - 1);
            match event.key {
                Key::Down => {
                    let next = (current + 1) % len;
                    s.composer.thinking_picker = Some(next);
                    tx.scroll_into_view_in("thinking-list", format!("thinking-option-{next}"));
                    true
                }
                Key::Up => {
                    let next = (current + len - 1) % len;
                    s.composer.thinking_picker = Some(next);
                    tx.scroll_into_view_in("thinking-list", format!("thinking-option-{next}"));
                    true
                }
                Key::Home => {
                    s.composer.thinking_picker = Some(0);
                    tx.scroll_into_view_in("thinking-list", "thinking-option-0");
                    true
                }
                Key::End => {
                    let next = len - 1;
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
                Key::Enter => commit_thinking_variant(
                    s,
                    variants[current].0.clone(),
                    variants[current].2.clone(),
                    tx,
                ),
                _ if is_space => commit_thinking_variant(
                    s,
                    variants[current].0.clone(),
                    variants[current].2.clone(),
                    tx,
                ),
                _ => false,
            }
        }
    }
}

fn persist_and_apply_thinking(
    s: &mut State,
    chosen_variant: Option<String>,
    chosen_ref: Option<serde_json::Value>,
) {
    let base = s
        .agent
        .as_ref()
        .and_then(|agent| agent.current.as_ref())
        .and_then(base_model_key)
        .map(|(p, id)| (p.to_owned(), id.to_owned()));
    if let Some((provider_id, model_id)) = base {
        crate::settings::set_model_thinking_selection(
            s,
            &provider_id,
            &model_id,
            chosen_variant.as_deref(),
        );
    }
    if let Some(reference) = chosen_ref
        && let Some(agent) = s.agent.as_mut()
    {
        agent.choose_model(reference);
    }
}

fn commit_thinking_variant(
    s: &mut State,
    chosen_variant: Option<String>,
    chosen: Option<serde_json::Value>,
    tx: &mut Tx,
) -> bool {
    if !tx.key_repeat() {
        s.composer.thinking_picker = None;
        persist_and_apply_thinking(s, chosen_variant, chosen);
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

pub fn view(
    s: &State,
    bounds: rune_theme_codenomad::interruption::SessionLayout,
    caret_pins: crate::chat::ComposerCaretPins,
    worktree: Option<El>,
    more: El,
) -> El {
    let scope = s.input_scope.clone();
    let locale = crate::strings::locale();
    let measured_width = s.tool_diff_preferences.composer_bounds.get()[2];
    let composer_width = if measured_width.is_finite() && measured_width > 0.0 {
        measured_width
    } else {
        s.shell.width()
    };
    let show_prefix = composer_width >= theme_composer::PREFIX_HIDE_BREAKPOINT;
    let compact = composer_width < theme_composer::COMPACT_PADDING_BREAKPOINT;
    let editor = editor(s, bounds, caret_pins);
    let retry = s.reader.as_ref().is_some_and(|reader| reader.can_retry());

    let mut context = theme_composer::context_row();
    let mut has_context = false;
    if let Some(worktree) = worktree {
        context = context.child(worktree);
        has_context = true;
    }
    if let Some(agent) = s.agent.as_ref() {
        if has_context {
            context = context.child(theme_composer::context_divider());
        }
        context = context.child(super::selectors::agent_trigger(
            s,
            agent,
            show_prefix,
            compact,
        ));
        has_context = true;

        let (model_value, model_aria, _) = current_model_labels(agent);
        let model_prefix = super::selectors::prefix_from_template(
            locale,
            "modelSelector.trigger.primary",
            "model",
        );
        let model_help = crate::settings::with_shortcut_label(s, &model_aria, "focus-model");
        context = context.child(theme_composer::context_divider()).child(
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
                    disabled: !super::model_picker::can_open(s),
                    weight: 1.35,
                    compact,
                },
                screen::action_tx(&scope, |s, tx| {
                    if !super::model_picker::can_open(s) {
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
            ),
        );

        let active_variant_owned = effective_thinking_variant(agent);
        let active_variant = active_variant_owned
            .as_deref()
            .unwrap_or(t("thinkingSelector.variant.default"));
        let thinking_full = catalogue::format(
            locale,
            "thinkingSelector.label",
            &[("variant", active_variant)],
        );
        let thinking_prefix =
            super::selectors::prefix_from_template(locale, "thinkingSelector.label", "variant");
        let thinking_help =
            crate::settings::with_shortcut_label(s, &thinking_full, "focus-variant");
        let thinking_disabled = !thinking_can_open(s);
        let thinking_open =
            s.composer.thinking_picker.is_some() && !thinking_disabled && !agent.picker;
        let key_scope = scope.clone();
        context = context.child(theme_composer::context_divider()).child(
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
                screen::action_tx(&scope, |s, tx| {
                    if !thinking_can_open(s) {
                        s.composer.thinking_picker = None;
                        return;
                    }
                    if s.composer.thinking_picker.is_some() {
                        s.composer.thinking_picker = None;
                    } else if let Some(agent) = s.agent.as_ref() {
                        let variants = thinking_variants(agent);
                        let initial = active_variant_index(s, agent, &variants);
                        if let Some(agent) = s.agent.as_mut() {
                            agent.close_picker();
                        }
                        s.composer.agent_picker = None;
                        s.composer.thinking_picker = Some(initial);
                        tx.focus("composer-thinking-selector", false);
                    }
                }),
                move |s: &mut State, event, tx| {
                    s.current_scope(&key_scope) && thinking_selector_key(s, event, tx)
                },
            ),
        );
    }
    if crate::git::placement_hold(s).is_some_and(|hold| hold.answered) {
        if has_context {
            context = context.child(theme_composer::context_divider());
        }
        context = context.child(crate::components::button_tx(
            "placement-retry",
            t("sessionList.loadError.retry"),
            s.screen.launcher().is_some_and(|launcher| launcher.pending),
            screen::action_tx(&scope, |s, _| crate::launcher::placement::retry(s)),
        ));
        has_context = true;
    }
    if !s.composer.shell_mode && s.composer.picker.command_unavailable(&s.draft.text) {
        let refresh: Action = Rc::new(screen::action_tx(&scope, |s, _| {
            s.composer.picker.refresh_commands(&s.reads, &s.wake);
        }));
        let click = refresh.clone();
        if has_context {
            context = context.child(theme_composer::context_divider());
        }
        context = context.child(
            git_panel::button(
                t("rune.refresh"),
                ButtonLook::WithIcon(&git_panel::REFRESH_CW),
                false,
                move |s, tx| click(s, tx),
            )
            .key("refresh-command-catalogue")
            .help(t("rune.refresh"))
            .on_key(enter_activate(refresh)),
        );
        has_context = true;
    }
    if s.composer.attachments_missing {
        if has_context {
            context = context.child(theme_composer::context_divider());
        }
        context = context.child(
            layout::button_tx(
                t("rune.attachments_keep_text"),
                false,
                screen::action_tx(&scope, |s, tx| {
                    s.composer.attachments_missing = false;
                    s.composer
                        .draft
                        .attachments
                        .retain(|part| matches!(part, super::draft::Attachment::Pasted { .. }));
                    crate::workspace::draft_changed(s, tx);
                }),
            )
            .key("keep-draft-text")
            .description_static(t("rune.attachments_missing")),
        );
    }

    let reading_badge = s.composer.device.busy().then(|| {
        rune_theme_codenomad::chip::status_badge(t("promptInput.attachFiles.reading"))
            .key("composer-reading-files")
    });
    let stop_active = s.phase == Phase::Streaming && s.agent.is_some();
    let stop_disabled = !stop_active || s.agent.as_ref().is_some_and(|agent| agent.stopping);
    let stop_button = theme_composer::stop_button(
        t("rune.stop"),
        t("promptInput.stopSession.ariaLabel"),
        t("promptInput.stopSession.title"),
        stop_disabled,
        screen::action_tx(&scope, super::actions::interrupt),
    );

    let send_aria = t(
        if !s.composer.shell_mode && s.phase.running() && crate::settings::queues_follow_ups(s) {
            "promptInput.send.queueAriaLabel"
        } else {
            "promptInput.send.ariaLabel"
        },
    );
    let send_disabled = !can_send(s);
    let (send_label, send_description) = if s.composer.shell_mode {
        (t("promptInput.send.ariaLabel"), None)
    } else {
        (t("promptInput.overlay.send"), Some(send_aria))
    };
    let send_button = theme_composer::send_button(
        send_label,
        send_description,
        crate::settings::with_shortcut_label(s, send_aria, super::shortcuts::Action::Send.id()),
        s.composer.shell_mode,
        send_disabled,
        screen::action_tx(&scope, super::actions::send_button),
    );
    let voice_button = match s.composer.voice.mode {
        super::speech::Mode::Off => None,
        super::speech::Mode::Dictation => Some(super::speech::button(s)),
        super::speech::Mode::Conversation => Some(super::live_voice::footer_button(s)),
    };
    let footer = theme_composer::footer_bar(
        context,
        theme_composer::trailing_actions(
            reading_badge,
            voice_button,
            more,
            stop_button,
            send_button,
            None,
        ),
    );

    let mut body = theme_composer::container_base(t("rune.prompt"))
        .children(crate::shell::status_permissions::confirmation(s))
        .children(super::speech::recovery_banner(s))
        .children(super::speech::error_notice(s));
    let pasted = std::cell::OnceCell::new();
    let mut attachments = s
        .composer
        .draft
        .attachments
        .iter()
        .enumerate()
        .filter(|(_, part)| {
            let super::draft::Attachment::Pasted { id, .. } = part else {
                return true;
            };
            pasted
                .get_or_init(|| {
                    super::long_paste::active_tokens(&s.draft)
                        .map(|(_, id)| id)
                        .collect::<std::collections::BTreeSet<_>>()
                })
                .contains(id)
        })
        .peekable();
    if attachments.peek().is_some() {
        let mut chips = theme_composer::attachments_bar();
        for (index, item) in attachments {
            use super::draft::Attachment;
            let (label, glyph, kind_description) = match item {
                Attachment::Pasted { id, .. } => (
                    format!("{} #{id}", t("messagePart.pastedText.summary")),
                    Some(&tree_icons::FILE_TEXT),
                    None,
                ),
                Attachment::Agent(name) => (format!("@{name}"), Some(&timeline_icons::BOT), None),
                Attachment::Skill { name, .. } => {
                    (name.clone(), None, Some(t("promptInput.skills.title")))
                }
                Attachment::Project {
                    name,
                    path,
                    directory,
                    ..
                } => {
                    let detail = catalogue::format(
                        locale,
                        "promptInput.attachFiles.projectDetail",
                        &[("path", path.as_str())],
                    );
                    let label = if path.ends_with(name.as_str()) {
                        detail
                    } else {
                        format!("{detail} ({name})")
                    };
                    (
                        label,
                        Some(workspace_tree::entry_icon(name, directory.then_some(false))),
                        None,
                    )
                }
                Attachment::Path(path) => (
                    catalogue::format(
                        locale,
                        "promptInput.attachFiles.projectDetail",
                        &[("path", path.as_str())],
                    ),
                    Some(workspace_tree::entry_icon(path, None)),
                    None,
                ),
                Attachment::Device {
                    name,
                    mime,
                    bytes,
                    token,
                } => {
                    let byte_count = bytes.len().to_string();
                    let detail = catalogue::format(
                        locale,
                        "promptInput.attachFiles.deviceDetail",
                        &[("name", name.as_str()), ("bytes", byte_count.as_str())],
                    );
                    let label = match token {
                        Some(token) if token != name => format!("{detail} ({token})"),
                        _ => detail,
                    };
                    (
                        label,
                        Some(if mime.starts_with("image/") {
                            &tree_icons::IMAGE
                        } else {
                            workspace_tree::entry_icon(name, None)
                        }),
                        None,
                    )
                }
            };
            let captured = item.clone();
            let remove_label = t("sessionView.attachments.removeAriaLabel");
            use rune_theme_codenomad::window_control::{CloseKind, close_button};
            let remove = close_button(
                CloseKind::Dismiss,
                remove_label,
                screen::action_tx(&scope, move |s, tx| {
                    if s.composer.draft.attachments.get(index) == Some(&captured) {
                        s.composer.draft.remove(&mut s.draft, index);
                        changed(s, tx);
                        tx.focus("composer", false);
                    }
                }),
            )
            .key(format!("remove-{index}"));
            let actions = match item {
                Attachment::Pasted { id, .. } => {
                    let id = *id;
                    let expand = theme_composer::expand_icon_button(
                        format!("expand-{index}"),
                        t("sessionView.attachments.expandPastedTextAriaLabel"),
                        t("sessionView.attachments.insertPastedTextTitle"),
                        screen::action_tx(&scope, move |s, tx| {
                            if super::long_paste::expand_into_editor(s, id) {
                                changed(s, tx);
                                tx.focus("composer", false);
                            }
                        }),
                    );
                    theme_composer::chip_actions(expand, remove)
                }
                _ => remove,
            };
            let mut chip =
                attachment::chip(&label, glyph, Some(actions)).key(format!("attachment-{index}"));
            if let Some(description) = kind_description {
                chip = chip.description_static(description);
            }
            chips = chips.child(chip);
        }
        body = body.child(theme_composer::attachments_section(chips));
    }
    let composer_body = body
        .child(theme_composer::editor_slot_focusable(
            editor,
            s.draft.focused,
            s.composer.shell_mode,
            screen::action_tx(&scope, |s, tx| {
                if !s.composer_editing_locked() {
                    tx.focus("composer", false);
                }
            }),
        ))
        .child(footer)
        .children(
            (retry || (s.history_error && s.phase != Phase::Failed)).then(|| {
                let label = t(if s.paging {
                    "rune.loading"
                } else {
                    "sessionList.loadError.retry"
                });
                let busy = s.paging
                    || s.phase == Phase::Failed
                    || !retry && (s.phase.reconnecting() || s.stream_offline);
                theme_composer::notice_slot(
                    "composer-history-retry-slot",
                    layout::button_tx(
                        label,
                        busy,
                        screen::action_tx(
                            &scope,
                            if retry {
                                crate::chat::reader::retry
                            } else {
                                crate::request_older
                            },
                        ),
                    )
                    .key("older"),
                )
            }),
        )
        .children(s.composer.builtin_slash.notice.as_ref().map(|notice| {
            theme_composer::notice_slot(
                "composer-slash-notice-slot",
                form_controls::field_error("composer-slash-notice", notice),
            )
        }))
        .children(s.composer.device.notice.as_ref().map(|notice| {
            theme_composer::dismissible_notice_slot(
                "composer-device-notice-slot",
                form_controls::field_error("composer-device-notice", notice),
                "composer-device-notice-dismiss",
                t("toolCall.question.actions.dismiss"),
                screen::action_tx(&scope, |s, tx| {
                    s.composer.device.clear_notice();
                    tx.focus("composer", false);
                }),
            )
        }))
        .children(s.composer.attachments_missing.then(|| {
            theme_composer::notice_slot(
                "composer-attachments-missing-slot",
                form_controls::field_error(
                    "composer-attachments-missing",
                    t("rune.attachments_missing"),
                ),
            )
        }))
        .children(s.composer.send_error.then(|| {
            theme_composer::notice_slot(
                "composer-send-error-slot",
                form_controls::field_error("composer-send-error", t("promptInput.send.errorTitle")),
            )
        }))
        .children(
            (s.composer.unconfirmed_id().is_some()
                || crate::workspace::has_unconfirmed(s)
                || crate::workspace::prompt_receipts_full(s)
                || super::actions::command_held(s))
            .then(|| {
                use super::actions::recover_draft;
                let key = "composer-unconfirmed-notice-slot";
                let receipt = recover_draft::receipt(s);
                let status = receipt
                    .as_deref()
                    .and_then(|id| recover_draft::status(s, id));
                let alert = form_controls::field_error(
                    "composer-unconfirmed-notice",
                    t(status.unwrap_or("missionsPanel.action.requestUpdateUncertain")),
                );
                if let Some(id) = receipt {
                    let warning = t("promptInput.send.keepDraftWarning");
                    let action = layout::explained_button_tx(
                        t("promptInput.send.keepDraft"),
                        !recover_draft::enabled(s, &id),
                        screen::action_tx(&scope, move |s, tx| recover_draft::start(s, &id, tx)),
                    )
                    .key("composer-keep-unconfirmed-draft")
                    .description(warning)
                    .help(warning);
                    theme_composer::notice_action_slot(key, alert, action)
                } else {
                    theme_composer::notice_slot(key, alert)
                }
            }),
        )
        .child(super::selectors::resize_handle(s));
    rune_theme_codenomad::live_voice::stack_above_composer(
        super::live_voice::view(s),
        composer_body,
    )
}

fn editor(
    s: &State,
    bounds: rune_theme_codenomad::interruption::SessionLayout,
    caret_pins: crate::chat::ComposerCaretPins,
) -> El {
    #[cfg(target_arch = "wasm32")]
    super::web_bang::install();
    let locked = s.composer_editing_locked();
    #[cfg(not(target_arch = "wasm32"))]
    let input_key = "input";
    #[cfg(target_arch = "wasm32")]
    let input_key = format!("input-{}", s.web_composer_input_epoch);
    s.composer.draft_was_empty.set(s.draft.text.is_empty());
    let shell_description = s
        .composer
        .shell_mode
        .then(|| t("promptInput.overlay.shellModeActive"));
    let shell_status =
        shell_description.filter(|_| !bounds.scrolls_stack() && s.draft.text.is_empty());
    let placeholder = t(if s.composer.shell_mode {
        "promptInput.placeholder.shell"
    } else {
        "promptInput.placeholder.default"
    });
    let mut input = layout::composer_input(&s.draft, placeholder)
        .key(input_key)
        .label(t("rune.prompt"));
    if let Some(status) = shell_description {
        input = input.description_static(status);
    }
    let scroll = s.tool_diff_preferences.composer_scroll.clone();
    if locked {
        return layout::composer_field_with_status(
            input.disabled(true),
            bounds,
            false,
            move |y, max| {
                scroll.set((y, max));
            },
            None,
            None,
            s.composer.shell_mode,
            shell_status,
        )
        .key("composer");
    }
    let scope = s.input_scope.clone();
    let key_scope = scope.clone();
    let paste_scope = scope.clone();
    let input = input
        .on_edit(screen::edit(&scope, screen::Editor::Composer))
        .on_input_change(screen::action_tx(&scope, changed))
        .on_input_key(move |s: &mut State, event, tx| {
            s.current_scope(&key_scope) && key(s, event, tx)
        })
        .on_input_paste(move |s: &mut State, content, tx| {
            #[cfg(target_arch = "wasm32")]
            super::web_bang::clear();
            if !s.current_scope(&paste_scope) || s.composer_editing_locked() {
                return true;
            }
            // Native Ctrl+V reads the clipboard itself (`clipboard::request`); this hook hears the
            // field's edit-menu paste (the Android selection toolbar) and every web paste.
            if super::device::paste(s, content) {
                return true;
            }
            super::long_paste::paste(s, content.text(), tx)
        });
    #[cfg(not(target_arch = "wasm32"))]
    let input = {
        let physical_scope = scope.clone();
        let menu_scope = scope.clone();
        let menu_look = layout::popup_menu_look();
        input
            .on_physical_input(move |s: &mut State, event, tx| {
                s.current_scope(&physical_scope) && super::clipboard::physical(s, event, tx)
            })
            .on_secondary_press(move |s: &mut State, point, tx| {
                if s.current_scope(&menu_scope) {
                    super::clipboard::menu(s, (point.x, point.y), menu_look.clone(), tx);
                }
            })
            .on_drop_files(move |s: &mut State, paths, _| {
                if s.current_scope(&scope) {
                    platform::device_picker::drop_files(s, paths);
                }
            })
    };
    crate::chat::reading::track_other_scroller_hover(
        layout::composer_field_with_status(
            input,
            bounds,
            s.draft.focused,
            move |y, max| {
                scroll.set((y, max));
            },
            caret_pins.inner,
            caret_pins.stack,
            s.composer.shell_mode,
            shell_status,
        )
        .key("composer")
        .drawn_rect_into(&s.tool_diff_preferences.composer_bounds)
        .on_layout_tx(|s: &mut State, rect, tx| {
            if !s.screen.is_launcher() {
                crate::chat::ToolDiffPreferences::composer_field_layout(s, rect, tx);
            } else {
                tx.live_only();
            }
        }),
        crate::chat::reading::HOVER_COMPOSER,
    )
}

pub fn overlays(s: &State, layer: &mut Vec<El>) {
    let scope = s.input_scope.clone();
    super::btw::overlay(s, layer);
    super::live_voice::overlay(s, layer);
    super::selectors::agent_overlay(s, layer);
    super::model_picker::overlay(s, layer);
    if let Some(highlighted) = s.composer.thinking_picker
        && thinking_menu_eligible(s)
        && let Some(agent) = s.agent.as_ref()
    {
        let variants = thinking_variants(agent);
        let locale = crate::strings::locale();
        let current_variant = effective_thinking_variant(agent);
        let active = (!variants.is_empty()).then(|| highlighted.min(variants.len() - 1));
        let label = catalogue::format(
            locale,
            "thinkingSelector.label",
            &[(
                "variant",
                current_variant
                    .as_deref()
                    .unwrap_or(t("thinkingSelector.variant.default")),
            )],
        );
        let mut list = col()
            .key("thinking-items")
            .full_width()
            .separate(Space::Xxs);
        for (index, (variant, name, reference)) in variants.iter().enumerate() {
            let selected = variant.as_deref() == current_variant.as_deref();
            let is_highlighted = active == Some(index);
            let chosen_variant = variant.clone();
            let chosen_ref = reference.clone();
            let press_scope = scope.clone();
            let hover_scope = scope.clone();
            list = list.child(model_picker::model_picker_row(
                format!("thinking-option-{index}"),
                name,
                None,
                selected,
                is_highlighted,
                false,
                move |s: &mut State, tx| {
                    if !s.current_scope(&press_scope) {
                        return;
                    }
                    s.composer.thinking_picker = None;
                    if thinking_can_open(s) {
                        persist_and_apply_thinking(s, chosen_variant.clone(), chosen_ref.clone());
                    }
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
            ));
        }
        let key_scope = scope.clone();
        let dismiss_scope = scope.clone();
        model_picker::thinking_picker_popover(
            "composer-thinking-selector",
            &label,
            move |s: &mut State, event, tx| {
                s.current_scope(&key_scope) && thinking_selector_key(s, event, tx)
            },
            move |s: &mut State, _tx| {
                if s.current_scope(&dismiss_scope) {
                    s.composer.thinking_picker = None;
                }
            },
            list,
            Some(s.shell.width()),
            layer,
        );
    }
    let picker = &s.composer.picker;
    if s.composer.shell_mode || !picker.open() {
        return;
    }
    let measured_width = s.tool_diff_preferences.composer_bounds.get()[2];
    let panel_width = if measured_width.is_finite() && measured_width > 0.0 {
        measured_width + 2.0
    } else {
        s.shell.width()
    };
    let generation = picker.generation;
    let mut list = col().key("prompt-picker-items").full_width();
    let mut last_section: Option<&'static str> = None;

    for (index, item) in picker.entries.iter().enumerate() {
        let (section_id, section_title) = match item {
            Item::Command(_) => ("commands", t("unifiedPicker.sections.commands")),
            Item::File(_) => ("files", t("unifiedPicker.sections.files")),
            Item::Agent(_) => ("agents", t("unifiedPicker.sections.agents")),
            Item::Skill(_) => ("skills", t("unifiedPicker.sections.skills")),
        };
        if last_section != Some(section_id) {
            list = list.child(prompt_picker::section_heading(
                format!("prompt-picker-section-{section_id}"),
                section_title,
                last_section.is_some(),
            ));
            last_section = Some(section_id);
        }
        let selected = index == picker.selected;
        let click_scope = scope.clone();
        let move_scope = scope.clone();
        let on_press = move |s: &mut State, tx: &mut Tx| {
            if s.current_scope(&click_scope) && generation == s.composer.picker.generation {
                choose(s, tx, index, false, false);
                tx.focus("composer", false);
            }
        };
        let on_pointer_move = move |s: &mut State, _, tx: &mut Tx| {
            if !s.current_scope(&move_scope) || !s.composer.picker.activate(index, generation) {
                tx.live_only();
            }
        };
        let row_key = item_key(index);
        let row_el = match item {
            Item::Command(cmd) => {
                let primary = format!("/{}", cmd.name);
                let desc = (!cmd.description.trim().is_empty()).then_some(cmd.description.as_str());
                prompt_picker::picker_row(
                    row_key,
                    prompt_picker::RowKind::Command,
                    &primary,
                    desc,
                    None,
                    &primary,
                    selected,
                    on_press,
                )
            }
            Item::File(file) => {
                let is_dir = file.kind == EntryKind::Directory;
                let (primary, secondary) = split_display_path(&file.path, is_dir);
                let kind = if is_dir {
                    prompt_picker::RowKind::Folder
                } else {
                    prompt_picker::RowKind::File
                };
                prompt_picker::picker_row(
                    row_key,
                    kind,
                    &primary,
                    secondary.as_deref(),
                    None,
                    &file.path,
                    selected,
                    on_press,
                )
            }
            Item::Agent(agent) => {
                let desc =
                    (!agent.description.trim().is_empty()).then_some(agent.description.as_str());
                let badge = (!agent.primary).then(|| t("unifiedPicker.badge.subagent"));
                prompt_picker::picker_row(
                    row_key,
                    prompt_picker::RowKind::Agent,
                    &agent.name,
                    desc,
                    badge,
                    &agent.name,
                    selected,
                    on_press,
                )
            }
            Item::Skill(skill) => {
                let desc =
                    (!skill.description.trim().is_empty()).then_some(skill.description.as_str());
                prompt_picker::picker_row(
                    row_key,
                    prompt_picker::RowKind::Skill,
                    &skill.name,
                    desc,
                    None,
                    &skill.name,
                    selected,
                    on_press,
                )
            }
        };
        list = list.child(row_el.on_pointer_move_local(on_pointer_move));
    }

    if picker.entries.is_empty() {
        let empty = t(if picker.loading() {
            "unifiedPicker.loading.searching"
        } else if picker.error() {
            "promptInput.skills.error"
        } else {
            "unifiedPicker.empty"
        });
        list = list.child(prompt_picker::empty_row(empty));
    }

    let title = t(if picker.slash() {
        "unifiedPicker.title.command"
    } else {
        "unifiedPicker.title.mention"
    });
    let loading_note = (picker.loading() && !picker.entries.is_empty())
        .then(|| t("unifiedPicker.loading.searching"));
    prompt_picker::popover::<State>(
        "prompt-picker",
        "session-composer",
        panel_width,
        s.shell.width(),
        title,
        loading_note,
        prompt_picker::scroll_list(list, picker.on_manual_scroll()),
        layer,
    );
}

fn split_display_path(raw: &str, directory: bool) -> (String, Option<String>) {
    let trimmed = raw.trim_end_matches('/');
    if trimmed == "." || trimmed.is_empty() {
        return (
            format!(". {}", t("unifiedPicker.sections.workspaceRoot")),
            None,
        );
    }
    let (parent, name) = match trimmed.rsplit_once('/') {
        Some((parent, name)) if !name.is_empty() => (Some(parent), name),
        _ => (None, trimmed),
    };
    let primary = if directory {
        format!("{name}/")
    } else {
        name.to_owned()
    };
    let secondary = parent.filter(|p| !p.is_empty()).map(|p| format!("{p}/"));
    (primary, secondary)
}

pub(crate) fn enter_shell_mode(s: &mut State, tx: &mut Tx) {
    #[cfg(target_arch = "wasm32")]
    super::web_bang::clear();
    s.composer.shell_mode = true;
    s.composer.agent_picker = None;
    s.composer.thinking_picker = None;
    s.composer.builtin_slash.notice = None;
    s.composer.mark_edited();
    s.composer.picker.reset();
    layout::announce_polite(tx, t("promptInput.overlay.shellModeActive"));
    crate::workspace::draft_changed(s, tx);
}

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn enter_shell_from_edit(s: &mut State, tx: &mut Tx, web_bang: bool) -> bool {
    if web_bang
        && !s.composer.shell_mode
        && !s.composer_editing_locked()
        && !s.composer.device.busy()
        && !s.draft.is_composing()
        && s.composer.draft_was_empty.get()
        && s.draft.text == "!"
        && s.draft.range() == (1, 1)
    {
        s.draft.clear();
        s.composer.draft_was_empty.set(true);
        enter_shell_mode(s, tx);
        return true;
    }
    false
}

pub(crate) fn changed(s: &mut State, tx: &mut Tx) {
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(read) = &s.composer.device.clipboard {
        read.set(false);
    }
    #[cfg(target_arch = "wasm32")]
    if enter_shell_from_edit(s, tx, super::web_bang::take()) {
        return;
    }
    s.composer.device.clear_notice();
    s.composer.builtin_slash.notice = None;
    s.composer.sync_undo_prefill_after_edit(&s.draft.text);
    s.composer.draft_was_empty.set(s.draft.text.is_empty());
    if s.composer.shell_mode {
        s.composer.picker.reset();
    } else {
        s.composer.picker.changed(&s.draft, &s.reads, &s.wake);
    }
    crate::workspace::draft_changed(s, tx);
}

fn choose(s: &mut State, tx: &mut Tx, index: usize, tab: bool, path_only: bool) {
    let adds_part = s.composer.picker.attachments_supported()
        && match s.composer.picker.entries.get(index) {
            Some(Item::File(_)) => !tab,
            Some(Item::Agent(_) | Item::Skill(_)) => true,
            _ => false,
        };
    if adds_part && s.composer.draft.active_count(&s.draft) >= super::draft::MAX_PARTS {
        layout::announce_polite(tx, t("promptInput.attachFiles.errorTitle"));
        return;
    }
    let previous = adds_part.then(|| (s.draft.clone(), s.composer.draft.clone()));
    if s.composer
        .picker
        .choose(&mut s.draft, &mut s.composer.draft, index, tab, path_only)
    {
        if let Some((edit, draft)) = previous
            && !crate::workspace::attachment_draft_admissible(s)
        {
            s.draft = edit;
            s.composer.draft = draft;
            s.composer.picker.changed(&s.draft, &s.reads, &s.wake);
            layout::announce_polite(tx, t("promptInput.attachFiles.errorTitle"));
            return;
        }
        if tab && s.composer.picker.open() {
            changed(s, tx);
        } else {
            crate::workspace::draft_changed(s, tx);
        }
    }
}

fn key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    use super::shortcuts::Action;
    if s.draft.is_composing() {
        return false;
    }
    if !s.screen.is_launcher()
        && crate::shell::shortcuts::is_session_busy(s)
        && Action::Background.matches(s, event, tx)
    {
        if !tx.key_repeat() {
            crate::chat::background_session(s);
        }
        return true;
    }
    #[cfg(not(target_arch = "wasm32"))]
    if event.edit_command() == Some('v') {
        super::clipboard::request(s, tx);
        return true;
    }
    if s.composer.device.busy()
        && (event.key == Key::Enter
            || Action::Send.matches(s, event, tx)
            || Action::Alternate.matches(s, event, tx)
            || Action::Newline.matches(s, event, tx))
    {
        return true;
    }
    if tx.key_repeat()
        && !s.composer.shell_mode
        && event.key == Key::Enter
        && (s.composer.picker.blocks_send()
            || s.composer.picker.selected_command(&s.draft.text).is_some())
    {
        return true;
    }
    if !s.composer.shell_mode
        && !s.composer_editing_locked()
        && !s.composer.device.busy()
        && s.draft.text.is_empty()
        && s.draft.range() == (0, 0)
        && !event.mods.ctrl
        && !event.mods.cmd
        && !event.mods.alt
        && !event.mods.logo
        && matches!(&event.key, Key::Text(text) if text == "!")
    {
        enter_shell_mode(s, tx);
        return true;
    }
    if !s.composer.shell_mode
        && matches!(event.key, Key::Backspace | Key::Delete)
        && s.composer
            .draft
            .delete_mention(&mut s.draft, event.key == Key::Backspace)
    {
        changed(s, tx);
        return true;
    }
    if s.composer.picker.open() {
        if s.composer.picker.key(&s.draft.text, event, tx) {
            return true;
        }
        if !s.composer.picker.entries.is_empty() {
            if matches!(event.key, Key::Enter | Key::Tab) {
                if !(event.mods.alt || event.mods.ctrl || event.mods.cmd || event.mods.logo) {
                    choose(
                        s,
                        tx,
                        s.composer.picker.selected,
                        event.key == Key::Tab,
                        event.key == Key::Enter && event.mods.shift,
                    );
                }
                return true;
            }
            if Action::Send.matches(s, event, tx)
                || Action::Alternate.matches(s, event, tx)
                || Action::Newline.matches(s, event, tx)
            {
                return true;
            }
        } else if matches!(event.key, Key::Enter | Key::Tab)
            || Action::Send.matches(s, event, tx)
            || Action::Alternate.matches(s, event, tx)
            || Action::Newline.matches(s, event, tx)
        {
            s.composer.picker.close(&s.draft.text);
        }
    }
    if s.composer.shell_mode {
        if Action::ExitShell.matches(s, event, tx) {
            if !tx.key_repeat() && !s.composer_editing_locked() {
                s.composer.exit_shell_mode();
                s.composer.picker.reset();
            }
            return true;
        }
        if event.key == Key::Backspace && s.draft.text.is_empty() && s.draft.range() == (0, 0) {
            s.composer.exit_shell_mode();
            s.composer.picker.reset();
            return true;
        }
    }
    if event.mods == rune::Mods::default()
        && event.key == Key::Escape
        && s.composer.live_voice.is_open()
    {
        if !tx.key_repeat() {
            super::live_voice::dismiss(s);
        }
        return true;
    }
    if super::speech::handle_escape(s, event, tx) {
        return true;
    }
    if super::btw::handle_escape(s, event, tx) {
        return true;
    }
    if event.mods == rune::Mods::default()
        && event.key == Key::Escape
        && s.composer.recall.is_some()
        && !s.composer.device.busy()
    {
        if !tx.key_repeat() {
            super::recall::restore(s);
            s.composer.picker.reset();
        }
        return true;
    }
    if !s.screen.is_launcher()
        && crate::shell::shortcuts::is_session_busy(s)
        && Action::SessionAbort.matches(s, event, tx)
    {
        if !tx.key_repeat() {
            crate::shell::shortcuts::confirm_escape_abort(s, tx);
        }
        return true;
    }
    if !crate::shell::shortcuts::is_session_busy(s) && Action::Blur.matches(s, event, tx) {
        if !tx.key_repeat() {
            s.composer.escape_abort_at = None;
            s.draft.focused = false;
            rune_theme_codenomad::layout::clear_focus(tx);
        }
        return true;
    }
    for (action, older) in [(Action::PreviousPrompt, true), (Action::NextPrompt, false)] {
        if action.matches(s, event, tx) && super::recall::step(s, older, false, tx) {
            return true;
        }
    }
    if !s.composer.picker.open()
        && !s.shell.header_menu_open
        && !super::menu::more_open(s)
        && !crate::settings::transcript_filters::is_open(s)
        && Action::Clear.matches(s, event, tx)
    {
        if !tx.key_repeat() {
            super::menu::clear(s, tx);
        }
        true
    } else if s.composer.shell_mode {
        if Action::Newline.matches(s, event, tx) {
            if !s.composer_editing_locked() {
                s.draft.insert("\n");
                changed(s, tx);
            }
            true
        } else if Action::Send.matches(s, event, tx) {
            if !tx.key_repeat() {
                send(s, tx, false);
            }
            true
        } else if Action::Alternate.matches(s, event, tx) || event.key == Key::Enter {
            true
        } else {
            super::menu::jump_key(s, event, tx)
        }
    } else if Action::Alternate.matches(s, event, tx) {
        if !tx.key_repeat() {
            send(s, tx, true);
        }
        true
    } else if Action::Newline.matches(s, event, tx) {
        if !s.composer_editing_locked() {
            s.draft.insert("\n");
            changed(s, tx);
        }
        true
    } else if Action::Send.matches(s, event, tx) {
        if !tx.key_repeat() {
            send(s, tx, false);
        }
        true
    } else if !s.composer.picker.open() {
        super::menu::jump_key(s, event, tx)
    } else {
        false
    }
}
