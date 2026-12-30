//! Prompt-style Agent and Thinking selectors for Mission execution settings and forms.
use super::{Highlight, PickerState, picker_step};
use crate::strings::t;
use codenomad_client::settings::missions::{FieldChoice, ProfileAgent};
use rune::{El, Key, KeyEvent, Tx, col, edit::TextEdit};
use rune_theme_codenomad::{
    Space,
    composer::model_picker::{self, ModelPickerFrame, ThinkingPickerFrame},
    layout::Layout,
    settings as chrome,
};

fn capitalize_first(input: &str) -> String {
    let mut chars = input.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
        None => String::new(),
    }
}

fn agent_display_name(agent: &ProfileAgent) -> String {
    if agent.name.trim().is_empty() {
        capitalize_first(&agent.id)
    } else {
        agent.name.clone()
    }
}

fn truncate_description(desc: &str) -> Option<String> {
    let trimmed = desc.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut chars = trimmed.chars();
    let prefix: String = chars.by_ref().take(50).collect();
    Some(if chars.next().is_some() {
        format!("{prefix}…")
    } else {
        prefix
    })
}

fn set_highlight(highlight: Option<Highlight<'_>>, index: usize, kind: &str, id: &str) {
    if let Some((active, active_id)) = highlight {
        *active = Some(index);
        *active_id = Some((kind.to_owned(), id.to_owned()));
    }
}

fn resolve_highlight(
    active: (Option<usize>, Option<&(String, String)>),
    items: &[(String, String)],
    default: usize,
) -> usize {
    let Some(index) = active.0 else {
        return default;
    };
    active
        .1
        .and_then(|pair| items.iter().position(|item| item == pair))
        .unwrap_or_else(|| index.min(items.len().saturating_sub(1)))
}

/// The form owning an agent selector.
pub(crate) trait AgentField: Clone + 'static {
    type State: 'static;
    fn search<'a>(&self, state: &'a mut Self::State) -> &'a mut TextEdit;
    fn highlight<'a>(&self, state: &'a mut Self::State) -> Option<Highlight<'a>>;
    fn set_open(&self, state: &mut Self::State, open: bool);
    fn choose(&self, state: &mut Self::State, choice: FieldChoice<String>);
}

pub(crate) struct AgentView<'a> {
    pub key: &'a str,
    pub label: &'a str,
    pub fill: bool,
    pub frame: &'static ModelPickerFrame,
    pub disabled: bool,
    pub open: Option<&'a PickerState>,
}

pub(crate) struct AgentChoices<'a> {
    pub agents: &'a [&'a ProfileAgent],
    pub current: &'a FieldChoice<String>,
    pub inherit_label: Option<&'a str>,
    pub empty_label: &'a str,
    pub catalog_loaded: bool,
}

#[derive(Clone)]
struct AgentOption {
    row_key: String,
    name: String,
    badge: Option<&'static str>,
    subtitle: Option<String>,
    identity: (String, String),
    choice: Option<FieldChoice<String>>,
    disabled: bool,
}

impl AgentChoices<'_> {
    fn closed_label(&self) -> String {
        match self.current {
            FieldChoice::Inherit => self.inherit_label.unwrap_or(self.empty_label).to_owned(),
            FieldChoice::Default => self.empty_label.to_owned(),
            FieldChoice::Value(id) => self
                .agents
                .iter()
                .find(|a| &a.id == id)
                .map(|a| agent_display_name(a))
                .unwrap_or_else(|| {
                    if self.catalog_loaded {
                        format!("{id} · {}", t("missions.control.profiles.unavailable"))
                    } else {
                        capitalize_first(id)
                    }
                }),
        }
    }

    fn options(&self, query: &str) -> Vec<AgentOption> {
        let q = query.trim().to_lowercase();
        let mut out = Vec::new();
        if q.is_empty()
            && let Some(label) = self.inherit_label
        {
            out.push(AgentOption {
                row_key: "agent-inherit".to_owned(),
                name: label.to_owned(),
                badge: None,
                subtitle: None,
                identity: ("inherit".to_owned(), String::new()),
                choice: Some(FieldChoice::Inherit),
                disabled: false,
            });
        }
        if let FieldChoice::Value(saved) = self.current
            && self.catalog_loaded
            && !self.agents.iter().any(|a| &a.id == saved)
            && (q.is_empty() || codenomad_client::contains_lowercased(saved, &q))
        {
            out.push(AgentOption {
                row_key: format!("agent-unavailable-{saved}"),
                name: format!("{saved} · {}", t("missions.control.profiles.unavailable")),
                badge: None,
                subtitle: None,
                identity: ("unavailable".to_owned(), saved.clone()),
                choice: None,
                disabled: true,
            });
        }
        for agent in self.agents {
            let name = agent_display_name(agent);
            if !q.is_empty()
                && !codenomad_client::contains_lowercased(&agent.id, &q)
                && !codenomad_client::contains_lowercased(&name, &q)
                && !codenomad_client::contains_lowercased(&agent.description, &q)
            {
                continue;
            }
            out.push(AgentOption {
                row_key: format!("agent-option-{}", agent.id),
                name,
                badge: (agent.mode == "subagent").then(|| t("agentSelector.badge.subagent")),
                subtitle: truncate_description(&agent.description),
                identity: ("agent".to_owned(), agent.id.clone()),
                choice: Some(FieldChoice::Value(agent.id.clone())),
                disabled: false,
            });
        }
        out
    }
}

fn commit_agent<F: AgentField>(
    field: &F,
    state: &mut F::State,
    current: &FieldChoice<String>,
    choice: FieldChoice<String>,
    trigger: &str,
    focus_visible: bool,
    tx: &mut Tx,
) {
    if &choice != current {
        field.choose(state, choice);
    }
    field.set_open(state, false);
    tx.focus(trigger, focus_visible);
}

/// Renders a prompt-style searchable agent picker without modifying model or thinking selections.
pub(crate) fn agent_view<F: AgentField>(
    field: F,
    view: AgentView<'_>,
    choices: AgentChoices<'_>,
    layers: &mut Vec<El>,
) -> El {
    let value = choices.closed_label();
    let frame = view.frame;
    let trigger = format!("{}-trigger", view.key);
    let open = view.open.filter(|_| !view.disabled);
    let picker = if view.fill {
        chrome::full_picker(view.key, view.label, &[value.as_str()])
    } else {
        chrome::picker(view.key, view.label, &[value.as_str()])
    };
    let is_open = open.is_some();
    let toggle = field.clone();
    let control = picker
        .current(Some(&value))
        .popover_key(frame.menu)
        .disabled(view.disabled)
        .open(is_open)
        .on_toggle_tx(move |s: &mut F::State, tx| {
            toggle.set_open(s, !is_open);
            if !is_open {
                tx.focus(frame.search, tx.focus_visible());
            }
        })
        .build_trigger();

    if let Some(state) = open {
        let items = choices.options(&state.search.text);
        let selectable: Vec<usize> = items
            .iter()
            .enumerate()
            .filter_map(|(idx, item)| (!item.disabled).then_some(idx))
            .collect();
        let identities: Vec<(String, String)> = selectable
            .iter()
            .map(|&idx| items[idx].identity.clone())
            .collect();
        let default_index = selectable
            .iter()
            .position(|&idx| items[idx].choice.as_ref() == Some(choices.current))
            .unwrap_or(0);
        let highlighted = resolve_highlight(state.active(), &identities, default_index);
        let highlighted_item = selectable.get(highlighted).copied();
        let active_descendant = highlighted_item.map(|idx| items[idx].row_key.clone());
        let current_value = choices.current.clone();

        let mut list = col().key("agent-items").full_width().separate(Space::Xxs);
        let mut selectable_pos = 0usize;
        for (idx, item) in items.iter().enumerate() {
            let selected = item.choice.as_ref() == Some(&current_value);
            let is_highlighted = highlighted_item == Some(idx);
            let hover_index = selectable_pos;
            let press_field = field.clone();
            let hover_field = field.clone();
            let press_choice = item.choice.clone();
            let press_current = current_value.clone();
            let press_trigger = trigger.clone();
            let hover_id = item.identity.clone();
            let hover_disabled = item.disabled;
            list = list.child(model_picker::model_picker_row_with_badge(
                item.row_key.clone(),
                &item.name,
                item.badge,
                item.subtitle.as_deref(),
                selected,
                is_highlighted,
                item.disabled,
                move |s: &mut F::State, tx| {
                    if let Some(choice) = press_choice.clone()
                        && press_field.highlight(s).is_some()
                    {
                        commit_agent(
                            &press_field,
                            s,
                            &press_current,
                            choice,
                            &press_trigger,
                            false,
                            tx,
                        );
                    }
                },
                move |s: &mut F::State, inside, tx| {
                    if inside && !hover_disabled && hover_field.highlight(s).is_some() {
                        set_highlight(
                            hover_field.highlight(s),
                            hover_index,
                            &hover_id.0,
                            &hover_id.1,
                        );
                        tx.live_only();
                    }
                },
            ));
            if !item.disabled {
                selectable_pos += 1;
            }
        }
        if items.is_empty() {
            list = list.child(model_picker::model_picker_empty(t("unifiedPicker.empty")));
        }

        let edit_field = field.clone();
        let clear_field = field.clone();
        let key_field = field.clone();
        let dismiss_field = field;
        let key_items = items;
        let key_selectable = selectable;
        let key_current = current_value;
        let key_trigger = trigger.clone();
        model_picker::agent_picker_popover_in(
            frame,
            &trigger,
            view.label,
            &state.search,
            t("agentSelector.placeholder"),
            t("sessionList.status.clear"),
            active_descendant,
            move |s: &mut F::State| edit_field.search(s),
            move |s: &mut F::State, tx| {
                if clear_field.highlight(s).is_some() {
                    *clear_field.search(s) = TextEdit::new("");
                    if let Some((active, active_id)) = clear_field.highlight(s) {
                        *active = None;
                        *active_id = None;
                    }
                    tx.focus(frame.search, tx.focus_visible());
                }
            },
            move |s: &mut F::State, event: &KeyEvent, tx: &mut Tx| {
                if key_field.highlight(s).is_none() {
                    return false;
                }
                let in_search = tx.focus_within(frame.search)
                    && !tx.focus_within(&format!("{}-clear", frame.search));
                let text_mods =
                    !(event.mods.ctrl || event.mods.cmd || event.mods.alt || event.mods.logo);
                if matches!(event.key, Key::Text(_) | Key::Backspace | Key::Delete)
                    && text_mods
                    && in_search
                {
                    set_highlight(key_field.highlight(s), 0, "", "");
                    return false;
                }
                if event.mods != rune::Mods::default() {
                    return false;
                }
                if event.key == Key::Escape {
                    if !tx.key_repeat() {
                        key_field.set_open(s, false);
                        tx.focus(&key_trigger, true);
                    }
                    return true;
                }
                if key_selectable.is_empty() {
                    return false;
                }
                let current_pos = match key_field.highlight(s) {
                    Some((active, id)) => {
                        resolve_highlight((*active, id.as_ref()), &identities, default_index)
                    }
                    None => return false,
                };
                if let Some(next) =
                    picker_step(&event.key, current_pos, key_selectable.len(), in_search)
                {
                    let next_item = &key_items[key_selectable[next]];
                    set_highlight(
                        key_field.highlight(s),
                        next,
                        &next_item.identity.0,
                        &next_item.identity.1,
                    );
                    tx.scroll_into_view_in(frame.list, next_item.row_key.clone());
                    return true;
                }
                if event.key == Key::Enter
                    && !tx.key_repeat()
                    && in_search
                    && let Some(choice) = key_items[key_selectable[current_pos]].choice.clone()
                {
                    commit_agent(&key_field, s, &key_current, choice, &key_trigger, true, tx);
                    return true;
                }
                false
            },
            move |s: &mut F::State, _| {
                if dismiss_field.highlight(s).is_some() {
                    dismiss_field.set_open(s, false);
                }
            },
            list,
            None,
            layers,
        );
    }
    control
}

/// The form owning a thinking-level selector.
pub(crate) trait ThinkingField: Clone + 'static {
    type State: 'static;
    fn highlight<'a>(&self, state: &'a mut Self::State) -> Option<Highlight<'a>>;
    fn set_open(&self, state: &mut Self::State, open: bool);
    fn choose(&self, state: &mut Self::State, choice: FieldChoice<String>);
}

pub(crate) struct ThinkingView<'a> {
    pub key: &'a str,
    pub label: &'a str,
    pub fill: bool,
    pub frame: &'static ThinkingPickerFrame,
    pub disabled: bool,
    pub open: Option<&'a PickerState>,
}

pub(crate) struct ThinkingChoices<'a> {
    pub variants: &'a [String],
    pub current: &'a FieldChoice<String>,
    pub inherit_label: Option<&'a str>,
    pub default_label: &'a str,
    pub model_catalogued: bool,
}

#[derive(Clone)]
struct ThinkingOption {
    row_key: String,
    label: String,
    identity: (String, String),
    choice: Option<FieldChoice<String>>,
    disabled: bool,
}

impl ThinkingChoices<'_> {
    fn closed_label(&self) -> String {
        match self.current {
            FieldChoice::Inherit => self.inherit_label.unwrap_or(self.default_label).to_owned(),
            FieldChoice::Default => self.default_label.to_owned(),
            FieldChoice::Value(variant) => {
                if self.model_catalogued && !self.variants.iter().any(|v| v == variant) {
                    format!("{variant} · {}", t("missions.control.profiles.unavailable"))
                } else {
                    variant.clone()
                }
            }
        }
    }

    fn options(&self) -> Vec<ThinkingOption> {
        let mut out = Vec::with_capacity(self.variants.len() + 3);
        if let Some(label) = self.inherit_label {
            out.push(ThinkingOption {
                row_key: "thinking-option-inherit".to_owned(),
                label: label.to_owned(),
                identity: ("inherit".to_owned(), String::new()),
                choice: Some(FieldChoice::Inherit),
                disabled: false,
            });
            out.push(ThinkingOption {
                row_key: "thinking-option-default".to_owned(),
                label: self.default_label.to_owned(),
                identity: ("default".to_owned(), String::new()),
                choice: Some(FieldChoice::Default),
                disabled: false,
            });
        } else {
            out.push(ThinkingOption {
                row_key: "thinking-option-default".to_owned(),
                label: self.default_label.to_owned(),
                identity: ("default".to_owned(), String::new()),
                choice: Some(FieldChoice::Inherit),
                disabled: false,
            });
        }
        if let FieldChoice::Value(saved) = self.current
            && self.model_catalogued
            && !self.variants.iter().any(|v| v == saved)
        {
            out.push(ThinkingOption {
                row_key: format!("thinking-option-unavailable-{saved}"),
                label: format!("{saved} · {}", t("missions.control.profiles.unavailable")),
                identity: ("unavailable".to_owned(), saved.clone()),
                choice: None,
                disabled: true,
            });
        }
        for (index, variant) in self.variants.iter().enumerate() {
            out.push(ThinkingOption {
                row_key: format!("thinking-option-{index}"),
                label: variant.clone(),
                identity: ("variant".to_owned(), variant.clone()),
                choice: Some(FieldChoice::Value(variant.clone())),
                disabled: false,
            });
        }
        out
    }
}

fn commit_thinking<F: ThinkingField>(
    field: &F,
    state: &mut F::State,
    current: &FieldChoice<String>,
    choice: FieldChoice<String>,
    trigger: &str,
    focus_visible: bool,
    tx: &mut Tx,
) {
    if &choice != current {
        field.choose(state, choice);
    }
    field.set_open(state, false);
    tx.focus(trigger, focus_visible);
}

/// Renders a prompt-style thinking-level picker showing raw variant identifiers.
pub(crate) fn thinking_view<F: ThinkingField>(
    field: F,
    view: ThinkingView<'_>,
    choices: ThinkingChoices<'_>,
    layers: &mut Vec<El>,
) -> El {
    let value = choices.closed_label();
    let frame = view.frame;
    let trigger = format!("{}-trigger", view.key);
    let open = view.open.filter(|_| !view.disabled);
    let picker = if view.fill {
        chrome::full_picker(view.key, view.label, &[value.as_str()])
    } else {
        chrome::picker(view.key, view.label, &[value.as_str()])
    };
    let is_open = open.is_some();
    let toggle = field.clone();
    let control = picker
        .current(Some(&value))
        .popover_key(frame.menu)
        .disabled(view.disabled)
        .open(is_open)
        .on_toggle_tx(move |s: &mut F::State, tx| {
            toggle.set_open(s, !is_open);
            if !is_open {
                tx.focus(frame.menu, tx.focus_visible());
            }
        })
        .build_trigger();

    if let Some(state) = open {
        let items = choices.options();
        let effective_current = match (choices.inherit_label, choices.current) {
            (None, FieldChoice::Default) => FieldChoice::Inherit,
            (_, choice) => choice.clone(),
        };
        let selectable: Vec<usize> = items
            .iter()
            .enumerate()
            .filter_map(|(idx, item)| (!item.disabled).then_some(idx))
            .collect();
        let identities: Vec<(String, String)> = selectable
            .iter()
            .map(|&idx| items[idx].identity.clone())
            .collect();
        let default_index = selectable
            .iter()
            .position(|&idx| items[idx].choice.as_ref() == Some(&effective_current))
            .unwrap_or(0);
        let highlighted = resolve_highlight(state.active(), &identities, default_index);
        let highlighted_item = selectable.get(highlighted).copied();
        let active_descendant = highlighted_item.map(|idx| items[idx].row_key.clone());

        let mut list = col()
            .key("thinking-items")
            .full_width()
            .separate(Space::Xxs);
        let mut selectable_pos = 0usize;
        for (idx, item) in items.iter().enumerate() {
            let selected = item.choice.as_ref() == Some(&effective_current);
            let is_highlighted = highlighted_item == Some(idx);
            let hover_index = selectable_pos;
            let press_field = field.clone();
            let hover_field = field.clone();
            let press_choice = item.choice.clone();
            let press_current = effective_current.clone();
            let press_trigger = trigger.clone();
            let hover_id = item.identity.clone();
            let disabled = item.disabled;
            list = list.child(
                model_picker::model_picker_row(
                    item.row_key.clone(),
                    &item.label,
                    None,
                    selected,
                    is_highlighted,
                    disabled,
                    move |s: &mut F::State, tx| {
                        if let Some(choice) = press_choice.clone()
                            && press_field.highlight(s).is_some()
                        {
                            commit_thinking(
                                &press_field,
                                s,
                                &press_current,
                                choice,
                                &press_trigger,
                                false,
                                tx,
                            );
                        }
                    },
                    move |s: &mut F::State, inside, tx| {
                        if inside && !disabled && hover_field.highlight(s).is_some() {
                            set_highlight(
                                hover_field.highlight(s),
                                hover_index,
                                &hover_id.0,
                                &hover_id.1,
                            );
                            tx.live_only();
                        }
                    },
                )
                .tab_index(-1),
            );
            if !item.disabled {
                selectable_pos += 1;
            }
        }

        let key_field = field.clone();
        let dismiss_field = field;
        let key_trigger = trigger.clone();
        model_picker::thinking_picker_popover_in(
            frame,
            &trigger,
            view.label,
            active_descendant,
            move |s: &mut F::State, event: &KeyEvent, tx: &mut Tx| {
                if event.mods != rune::Mods::default() || key_field.highlight(s).is_none() {
                    return false;
                }
                if event.key == Key::Escape {
                    if !tx.key_repeat() {
                        key_field.set_open(s, false);
                        tx.focus(&key_trigger, true);
                    }
                    return true;
                }
                if selectable.is_empty() {
                    return false;
                }
                let current_pos = match key_field.highlight(s) {
                    Some((active, id)) => {
                        resolve_highlight((*active, id.as_ref()), &identities, default_index)
                    }
                    None => return false,
                };
                if let Some(next) = picker_step(&event.key, current_pos, selectable.len(), false) {
                    let next_item = &items[selectable[next]];
                    set_highlight(
                        key_field.highlight(s),
                        next,
                        &next_item.identity.0,
                        &next_item.identity.1,
                    );
                    tx.scroll_into_view_in(frame.list, next_item.row_key.clone());
                    return true;
                }
                let is_space = matches!(&event.key, Key::Text(ch) if ch == " ");
                if (event.key == Key::Enter || is_space)
                    && !tx.key_repeat()
                    && let Some(choice) = items[selectable[current_pos]].choice.clone()
                {
                    commit_thinking(
                        &key_field,
                        s,
                        &effective_current,
                        choice,
                        &key_trigger,
                        true,
                        tx,
                    );
                    return true;
                }
                false
            },
            move |s: &mut F::State, _| {
                if dismiss_field.highlight(s).is_some() {
                    dismiss_field.set_open(s, false);
                }
            },
            list,
            None,
            layers,
        );
    }
    control
}
