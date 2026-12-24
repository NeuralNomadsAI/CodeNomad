use super::{
    Actions, ErrorMessage, Intent, PruneConfirmation, ReturnFocus, available, can_fork, can_revert,
    forks, show_delete_parts, start,
};
use crate::chat::queue;
use crate::{
    Message, State,
    content::Part,
    screen,
    strings::{locale, t},
};
use codenomad_client::{inbox::QueuedPrompt, prompt::Delivery};
use rune::{El, Tx};
use rune_theme_codenomad::{
    action_menu::{self, Item, Menu, MenuTrigger},
    catalogue, layout,
    transcript::{self, QueuedActionIcon},
};
use std::rc::Rc;

fn at(s: &mut State) -> Option<&mut action_menu::State<State>> {
    Some(&mut s.transcript_display.messages.menu)
}

fn lookup<'a>(s: &'a State, id: &str) -> Option<&'a crate::history::Row> {
    s.transcript_display
        .messages
        .visible(&s.messages)
        .iter()
        .find(|message| message.id == id)
}

fn raw(message: &Message) -> String {
    if message.role == "user" || message.parts.is_empty() {
        return message.body.clone();
    }
    message
        .parts
        .iter()
        .filter_map(|part| match part {
            Part::Text(part) if !part.text.trim().is_empty() => Some(part.text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn copy(s: &State, id: &str) -> impl Fn(&mut State, &mut Tx) + 'static {
    let id = id.to_owned();
    screen::action_tx(&s.input_scope, move |s, tx| {
        if let Some(message) = lookup(s, &id).cloned() {
            if let Some(digest) = message.truncated_user_digest() {
                crate::chat::tools::children::Children::copy_prompt(s, message, digest, tx);
                return;
            }
            let source = raw(&message);
            if !source.trim().is_empty() {
                s.transcript_display.children.cancel_copy();
                tx.copy(source);
            }
        }
    })
}

#[derive(Clone, Copy)]
enum ActionKind {
    Copy,
    Speak { loading: bool, playing: bool },
    Fork { loading: bool },
    Revert,
    Prune { loading: bool },
    Queued(QueuedActionIcon),
}

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Target {
    Message { id: String, segment: String },
    Queued(String),
}

impl Target {
    fn key(&self) -> String {
        match self {
            Self::Message { segment, .. } => format!("message-actions-{segment}"),
            Self::Queued(id) => format!("queued-actions-{id}"),
        }
    }
}

impl ReturnFocus {
    fn restore(self, s: &State, tx: &mut Tx) {
        let key = match self {
            Self::Control(key) => key,
            Self::Message { segment, .. } if is_narrow(s) => {
                format!("message-actions-{segment}:trigger")
            }
            Self::Message { action, segment } => format!("{action}-message-{segment}"),
        };
        tx.return_focus(key, tx.focus_visible());
    }
}

struct ActionEntry {
    kind: ActionKind,
    menu_key: &'static str,
    inline_key: String,
    label: &'static str,
    description: Option<&'static str>,
    disabled: bool,
    press: Rc<dyn Fn(&mut State, &mut Tx)>,
}

fn collect_message_technical_parts(
    message: &Message,
    tools: &mut usize,
    reasoning: &mut usize,
    targets: &mut Vec<super::PartTarget>,
) {
    for part in &message.parts {
        match part {
            Part::Tool(tool) => {
                *tools += 1;
                targets.push(super::tool_target(&message.id, &tool.id));
            }
            Part::Reasoning(part) => {
                *reasoning += 1;
                targets.push(super::reasoning_target(&message.id, part));
            }
            _ => {}
        }
    }
}

/// Collects all technical (`Tool` + `Reasoning`) parts belonging to the assistant turn ending at
/// `message`, walking backward across preceding completed assistant messages until the prior
/// response text boundary or user message (matching Solid `getTechnicalCleanupParts`).
fn has_turn_technical_parts(s: &State, message: &Message) -> bool {
    if message
        .parts
        .iter()
        .any(|part| matches!(part, Part::Tool(_) | Part::Reasoning(_)))
    {
        return true;
    }
    let visible = s.transcript_display.messages.visible(&s.messages);
    let Some(pos) = visible.iter().position(|row| row.id == message.id) else {
        return false;
    };
    for row in visible[..pos].iter().rev() {
        if row.role != "assistant" || !row.completed {
            break;
        }
        if row.parts.is_empty() {
            if !row.body.trim().is_empty() {
                break;
            }
            continue;
        }
        for part in row.parts.iter().rev() {
            match part {
                Part::Text(t) if !t.text.trim().is_empty() => return false,
                Part::Tool(_) | Part::Reasoning(_) => return true,
                _ => {}
            }
        }
    }
    false
}

fn turn_technical_targets(
    s: &State,
    message: &Message,
) -> (usize, usize, Vec<super::PartTarget>, bool) {
    let mut tools = 0usize;
    let mut reasoning = 0usize;
    let mut targets = Vec::new();
    let mut spans_turn = false;

    let visible = s.transcript_display.messages.visible(&s.messages);
    if let Some(pos) = visible.iter().position(|row| row.id == message.id) {
        let mut preceding_parts: Vec<(bool, super::PartTarget)> = Vec::new();
        'turn: for row in visible[..pos].iter().rev() {
            if row.role != "assistant" || !row.completed {
                break;
            }
            if row.parts.is_empty() {
                if !row.body.trim().is_empty() {
                    break;
                }
                continue;
            }
            for part in row.parts.iter().rev() {
                match part {
                    Part::Text(t) if !t.text.trim().is_empty() => break 'turn,
                    Part::Tool(tool) => {
                        preceding_parts.push((true, super::tool_target(&row.id, &tool.id)));
                    }
                    Part::Reasoning(part) => {
                        preceding_parts.push((false, super::reasoning_target(&row.id, part)));
                    }
                    _ => {}
                }
            }
        }
        preceding_parts.reverse();
        if !preceding_parts.is_empty() {
            spans_turn = true;
            for (is_tool, target) in preceding_parts {
                if is_tool {
                    tools += 1;
                } else {
                    reasoning += 1;
                }
                targets.push(target);
            }
        }
    }
    collect_message_technical_parts(message, &mut tools, &mut reasoning, &mut targets);
    (tools, reasoning, targets, spans_turn)
}

fn entries_with_id(s: &State, message: &Message, scope_id: &str) -> Vec<ActionEntry> {
    let owner = &s.transcript_display.messages;
    let user = message.role == "user";
    let eligible = user || message.role == "assistant" && message.completed;
    let id = &message.id;
    let mut actions = Vec::new();
    let focus = |action| ReturnFocus::Message {
        action,
        segment: scope_id.to_owned(),
    };
    let copyable = if user {
        message.truncated_user_digest().is_some() || !message.body.trim().is_empty()
    } else {
        !raw(message).trim().is_empty()
    };
    if copyable {
        actions.push(ActionEntry {
            kind: ActionKind::Copy,
            menu_key: "copy",
            inline_key: format!("copy-message-{scope_id}"),
            label: t("messageItem.actions.copy"),
            description: None,
            disabled: false,
            press: Rc::new(copy(s, id)),
        });
    }
    if !user && message.completed && copyable && s.composer.voice.tts_available(s) {
        let playback_state = owner.speech.state_for(id);
        let loading = playback_state == crate::chat::speech::MessagePlaybackState::Loading;
        let playing = playback_state == crate::chat::speech::MessagePlaybackState::Playing;
        let label = t(if loading {
            "messageItem.actions.generatingSpeech"
        } else if playing {
            "messageItem.actions.stopSpeech"
        } else {
            "messageItem.actions.speak"
        });
        let id_owned = id.clone();
        let return_focus = focus("speak");
        actions.push(ActionEntry {
            kind: ActionKind::Speak { loading, playing },
            menu_key: "speak",
            inline_key: format!("speak-message-{scope_id}"),
            label,
            description: None,
            disabled: !loading && !playing && s.composer.voice.is_recording(),
            press: Rc::new(screen::action_tx(&s.input_scope, move |s, _| {
                if let Some(row) = lookup(s, &id_owned) {
                    let text = raw(row);
                    crate::chat::speech::toggle(s, id_owned.clone(), text, return_focus.clone());
                }
            })),
        });
    }
    // A sent message still only in the inbox has no native row to fork after.
    if let Some(backend) = &owner.backend
        && eligible
        && !s.composer.is_optimistic(id)
    {
        let id_owned = id.clone();
        let return_focus = focus("fork");
        let loading = s.forks.running(backend, id);
        actions.push(ActionEntry {
            kind: ActionKind::Fork { loading },
            menu_key: "fork",
            inline_key: format!("fork-message-{scope_id}"),
            label: t("messageItem.actions.forkTitle"),
            description: None,
            disabled: loading || !can_fork(s),
            press: Rc::new(screen::action_tx(&s.input_scope, move |s, _| {
                if !s.composer.is_optimistic(&id_owned)
                    && lookup(s, &id_owned).is_some_and(|row| row.role == "user" || row.completed)
                {
                    forks::start(s, id_owned.clone(), return_focus.clone());
                }
            })),
        });
    }
    // Nor anything to revert to.
    if user && owner.backend.is_some() && !s.composer.is_optimistic(id) {
        let id_owned = id.clone();
        let return_focus = focus("revert");
        actions.push(ActionEntry {
            kind: ActionKind::Revert,
            menu_key: "revert",
            inline_key: format!("revert-message-{scope_id}"),
            label: t("messageItem.actions.revertTitle"),
            description: None,
            disabled: !can_revert(s),
            press: Rc::new(screen::action_tx(&s.input_scope, move |s, _| {
                if let Some(row) = lookup(s, &id_owned)
                    .filter(|row| row.role == "user")
                    .filter(|_| !s.composer.is_optimistic(&id_owned))
                    .cloned()
                {
                    start(s, Intent::Edit(row), Some(return_focus.clone()));
                }
            })),
        });
    }
    if eligible
        && !user
        && (show_delete_parts(s) || owner.pruning(id))
        && has_turn_technical_parts(s, message)
    {
        let id_owned = id.clone();
        let return_focus = focus("prune");
        let loading = owner.pruning(id);
        actions.push(ActionEntry {
            kind: ActionKind::Prune { loading },
            menu_key: "delete-technical-parts",
            inline_key: format!("prune-message-{scope_id}"),
            label: t(if loading {
                "messagePart.actions.deleting"
            } else {
                "messageItem.actions.deleteTechnicalParts"
            }),
            description: owner
                .backend
                .is_none()
                .then(|| t("history.sessionUnavailable")),
            disabled: !available(s) || owner.backend.is_none(),
            press: Rc::new(screen::action_tx(&s.input_scope, move |s, _| {
                let Some(row) = lookup(s, &id_owned)
                    .filter(|row| row.role == "assistant" && row.completed)
                    .cloned()
                else {
                    return;
                };
                let (tools, reasoning, targets, spans_turn) = turn_technical_targets(s, &row);
                if targets.is_empty() {
                    return;
                }
                if !spans_turn {
                    start(
                        s,
                        Intent::PreviewPrune(id_owned.clone()),
                        Some(return_focus.clone()),
                    );
                } else if available(s) && s.transcript_display.messages.backend.is_some() {
                    s.transcript_display.messages.confirmation = Some((
                        Rc::downgrade(&s.input_scope),
                        PruneConfirmation::Turn {
                            anchor: id_owned.clone(),
                            tools,
                            reasoning,
                            targets,
                        },
                        Some(return_focus.clone()),
                    ));
                }
            })),
        });
    }
    actions
}

fn inline_button(entry: ActionEntry) -> El {
    let press = entry.press;
    let button = match entry.kind {
        ActionKind::Copy => transcript::copy_action(entry.label, move |s, tx| press(s, tx)),
        ActionKind::Speak { loading, playing } => transcript::speak_action(
            entry.label,
            loading,
            playing,
            entry.disabled,
            move |s, tx| press(s, tx),
        ),
        ActionKind::Fork { loading } => {
            transcript::fork_action(entry.label, loading, entry.disabled, move |s, tx| {
                press(s, tx)
            })
        }
        ActionKind::Revert => {
            transcript::revert_action(entry.label, entry.disabled, move |s, tx| press(s, tx))
        }
        ActionKind::Prune { loading } => transcript::prune_action(
            entry.label,
            entry.description,
            loading,
            entry.disabled,
            move |s, tx| press(s, tx),
        ),
        ActionKind::Queued(icon) => {
            icon.button(entry.label, entry.disabled, move |s, tx| press(s, tx))
        }
    };
    button.key(entry.inline_key)
}

fn queued_entries(s: &State, item: &QueuedPrompt) -> Vec<ActionEntry> {
    let (glyph, label, delivery) = match item.delivery {
        Delivery::Queue => (
            QueuedActionIcon::Steer,
            "promptQueue.actions.steer",
            Delivery::Steer,
        ),
        Delivery::Steer => (
            QueuedActionIcon::Requeue,
            "promptQueue.actions.queue",
            Delivery::Queue,
        ),
    };
    let unavailable = !queue::available(s);
    let mut entries = Vec::with_capacity(4);
    if queue::can_copy(item) {
        entries.push((
            "copy",
            QueuedActionIcon::Copy,
            if queue::is_copied(s, &item.id) {
                "messageItem.actions.copied"
            } else {
                "messageItem.actions.copy"
            },
            queue::Action::Copy,
            false,
        ));
    }
    entries.push((
        "delivery",
        glyph,
        label,
        queue::Action::Delivery(delivery),
        unavailable,
    ));
    if item.editable {
        entries.push((
            "edit",
            QueuedActionIcon::Edit,
            "promptQueue.actions.edit",
            queue::Action::Edit,
            unavailable || !queue::can_edit(s),
        ));
    }
    entries.push((
        "remove",
        QueuedActionIcon::Remove,
        "promptQueue.actions.remove",
        queue::Action::Remove,
        unavailable,
    ));
    entries
        .into_iter()
        .map(|(key, glyph, label, action, disabled)| {
            let id = item.id.clone();
            ActionEntry {
                kind: ActionKind::Queued(glyph),
                menu_key: key,
                inline_key: format!("queued-{key}-{id}"),
                label: t(label),
                description: None,
                disabled,
                press: Rc::new(screen::action_tx(&s.input_scope, move |s, tx| {
                    queue::invoke(s, &id, action, tx)
                })),
            }
        })
        .collect()
}

fn queued_inline_focus_target(s: &State, id: &str) -> Option<String> {
    let item = queue::pending_row(s, id)?;
    if queue::can_copy(item) {
        Some(format!("queued-copy-{id}"))
    } else if queue::available(s) {
        Some(format!("queued-delivery-{id}"))
    } else {
        None
    }
}

fn controls(
    s: &State,
    target: Target,
    actions: Vec<ActionEntry>,
) -> Option<(Rc<Menu<State>>, Option<&'static str>)> {
    if actions.is_empty()
        || matches!(actions.as_slice(), [entry] if matches!(entry.kind, ActionKind::Copy))
    {
        return None;
    }
    // What the closed menu shows as running.
    let busy = actions.iter().find_map(|entry| match entry.kind {
        ActionKind::Prune { loading: true } => Some("messagePart.actions.deleting"),
        ActionKind::Fork { loading: true } => Some("messageItem.actions.forkTitle"),
        _ => None,
    });
    let items: Vec<Rc<Item<State>>> = actions
        .into_iter()
        .map(|entry| {
            let press = entry.press;
            let mut item = Item::new(entry.menu_key, entry.label, move |s, tx| press(s, tx));
            item.disabled = entry.disabled;
            item.description = entry.description.map(Into::into);
            if let ActionKind::Queued(icon) = entry.kind {
                item.icon = Some(Rc::new(move || icon.menu_icon()));
            }
            Rc::new(item)
        })
        .collect();
    let mut menu = Menu::new(&target.key(), t("messageItem.actions.more"), items);
    let scope = s.input_scope.clone();
    menu.on_open_change = Some(Rc::new(move |s, open, tx| {
        if s.current_scope(&scope) {
            let next = open.then(|| target.clone());
            if s.transcript_display.messages.open_menu != next {
                if !open
                    && let Target::Queued(id) = &target
                    && !queue_is_narrow(s)
                    && let Some(inline_key) = queued_inline_focus_target(s, id)
                {
                    tx.return_focus(inline_key, tx.focus_visible());
                }
                s.transcript_display.messages.open_menu = next;
                s.revision += 1;
            }
        }
    }));
    Some((Rc::new(menu), busy))
}

fn parts(s: &State, (menu, busy): (Rc<Menu<State>>, Option<&str>)) -> (El, Option<El>) {
    let trigger = match busy {
        Some(running) => transcript::busy_menu_trigger(&menu.label, t(running)),
        None => MenuTrigger::compact(&menu.label),
    };
    action_menu::view(
        &s.transcript_display.messages.menu,
        at,
        menu,
        trigger,
        s.tool_diff_preferences.history_width(),
    )
}

fn is_narrow(s: &State) -> bool {
    !transcript::inline_actions_fit(s.tool_diff_preferences.history_bounds.get()[2])
}

fn queue_is_narrow(s: &State) -> bool {
    !transcript::queued_inline_actions_fit(s.tool_diff_preferences.history_width())
}

fn open_entries(s: &State, target: &Target) -> Option<Vec<ActionEntry>> {
    match target {
        Target::Message { id, segment } if is_narrow(s) => {
            Some(entries_with_id(s, lookup(s, id)?, segment))
        }
        Target::Queued(id) => Some(queued_entries(s, queue::pending_row(s, id)?)),
        _ => None,
    }
}

pub(in crate::chat) fn queued_actions_open(s: &State, id: &str) -> bool {
    matches!(&s.transcript_display.messages.open_menu, Some(Target::Queued(open)) if open == id)
}

pub(in crate::chat) fn queued_actions(s: &State, item: &QueuedPrompt) -> Vec<El> {
    let entries = queued_entries(s, item);
    if queue_is_narrow(s) || queued_actions_open(s, &item.id) {
        if let Some(menu) = controls(s, Target::Queued(item.id.clone()), entries) {
            return vec![parts(s, menu).0];
        }
        return Vec::new();
    }
    entries.into_iter().map(inline_button).collect()
}

pub(in crate::chat) fn resize_queue_focus(s: &State, from: f32, to: f32, tx: &mut Tx) {
    let was_inline = transcript::queued_inline_actions_fit(from);
    let is_inline = transcript::queued_inline_actions_fit(to);
    if was_inline == is_inline {
        return;
    }
    let Some(id) = tx.focused().and_then(queue::focused_action_owner) else {
        return;
    };
    if queue::pending_row(s, id).is_none() || queued_actions_open(s, id) {
        return;
    }
    let target = if !is_inline {
        format!("queued-actions-{id}:trigger")
    } else if let Some(inline_key) = queued_inline_focus_target(s, id) {
        inline_key
    } else {
        return;
    };
    tx.return_focus(target, tx.focus_visible());
}

pub(in crate::chat) fn actions_with_id(s: &State, message: &Message, scope_id: &str) -> Vec<El> {
    if is_narrow(s) {
        if let Some(menu) = controls(
            s,
            Target::Message {
                id: message.id.clone(),
                segment: scope_id.to_owned(),
            },
            entries_with_id(s, message, scope_id),
        ) {
            return vec![parts(s, menu).0];
        }
        return entries_with_id(s, message, scope_id)
            .into_iter()
            .map(inline_button)
            .collect();
    }
    entries_with_id(s, message, scope_id)
        .into_iter()
        .map(inline_button)
        .collect()
}

pub(in crate::chat) fn overlays(s: &State, layers: &mut Vec<El>) {
    let owner = &s.transcript_display.messages;
    if let Some(target) = &owner.open_menu
        && let Some(entries) = open_entries(s, target)
        && let Some(menu) = controls(s, target.clone(), entries)
        && let Some(popup) = parts(s, menu).1
    {
        layers.push(popup);
    }
    if let Some((scope, confirmation, _)) = &owner.confirmation
        && scope.ptr_eq(&Rc::downgrade(&s.input_scope))
    {
        let owner_scope = scope.clone();
        let (tools, reasoning) = match confirmation {
            PruneConfirmation::Single(preview) => preview.counts(),
            PruneConfirmation::Turn {
                tools, reasoning, ..
            } => (*tools, *reasoning),
        };
        let message = catalogue::format(
            locale(),
            "messageItem.actions.deleteTechnicalParts.confirmMessage",
            &[
                ("toolCount", &tools.to_string()),
                ("reasoningCount", &reasoning.to_string()),
            ],
        );
        layers.push(layout::confirmation_danger(
            &message,
            t("alertDialog.actions.cancel"),
            t("messageItem.actions.deleteTechnicalParts.confirmLabel"),
            move |s: &mut State, accepted, tx| {
                if !owner_scope.ptr_eq(&Rc::downgrade(&s.input_scope)) {
                    return;
                }
                let Some((_, confirmation, back)) =
                    s.transcript_display.messages.confirmation.take()
                else {
                    return;
                };
                if !accepted {
                    if let Some(back) = back {
                        back.restore(s, tx);
                    }
                    return;
                }
                match confirmation {
                    PruneConfirmation::Single(preview) => start(s, Intent::Prune(preview), back),
                    PruneConfirmation::Turn {
                        anchor, targets, ..
                    } => {
                        super::delete_parts_with_anchor(s, Some(anchor), back, targets);
                    }
                }
            },
        ));
    }
}

pub(crate) fn error_overlay(s: &State) -> Option<El> {
    let error = s.transcript_display.messages.errors.front()?;
    let scope = error.scope.clone();
    if !scope.ptr_eq(&Rc::downgrade(&s.input_scope)) {
        return None;
    }
    let message = match &error.message {
        ErrorMessage::Key(key) => t(key),
        ErrorMessage::Text(message) => message,
    };
    Some(transcript::error_dialog(
        t(error.title),
        message,
        t("alertDialog.actions.ok"),
        move |s: &mut State, tx: &mut Tx| {
            if !scope.ptr_eq(&Rc::downgrade(&s.input_scope)) {
                return;
            }
            let errors = &mut s.transcript_display.messages.errors;
            let back = errors.pop_front().and_then(|error| error.return_focus);
            if let Some(next) = errors.front_mut() {
                if next.return_focus.is_none() {
                    next.return_focus = back;
                }
            } else if let Some(back) = back {
                back.restore(s, tx);
            }
        },
    ))
}

pub(in crate::chat) fn restore(s: &State) -> impl Iterator<Item = El> {
    let owner = &s.transcript_display.messages;
    owner
        .boundary
        .is_some()
        .then(|| {
            layout::button(
                t("commands.redoLastMessage.label"),
                !available(s) || !owner.can_restore(),
                screen::action(&s.input_scope, |s| {
                    start(
                        s,
                        Intent::Restore,
                        Some(ReturnFocus::Control("restore-message-history".into())),
                    );
                }),
            )
            .key("restore-message-history")
        })
        .into_iter()
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    if let Some(target) = s.transcript_display.messages.open_menu.clone()
        && match &target {
            Target::Message { id, .. } => !is_narrow(s) || lookup(s, id).is_none(),
            Target::Queued(id) => queue::pending_row(s, id).is_none(),
        }
    {
        action_menu::clear(s, at, &target.key(), tx);
        s.transcript_display.messages.open_menu = None;
    }
    action_menu::poll(s, at, tx)
}

pub(super) fn close(owner: &mut Actions) {
    owner.menu = Default::default();
    owner.open_menu = None;
    owner.confirmation = None;
    owner.errors.clear();
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod long_prompt;
