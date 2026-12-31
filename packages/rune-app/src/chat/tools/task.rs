mod delivery;
mod steps;

#[cfg(test)]
mod anchor_tests;
#[cfg(test)]
mod tests;

pub(in crate::chat) use delivery::{DeliveryCache, delivery, is_task};
pub(super) use delivery::{child, detail, output, parent_child};

#[cfg(test)]
use steps::{key_matches_row, legacy_identities, step_contains_link};

use super::{
    Display, Tool,
    children::{Children, CopyKey, ReportCopyKey, STEP_LIMIT},
    string,
};
use crate::{
    State, screen,
    strings::{locale, t},
};
use rune::{El, col, text};
use rune_theme_codenomad::{
    Space, TextRole, catalogue,
    layout::{self, Layout},
    timeline::search::Query,
    tool_card,
};
use std::sync::Arc;

pub(super) const PANE_LIMIT: usize = 20_000;
pub(in crate::chat) const MAX_DEPTH: usize = 12;

fn bounded_meta_label(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| trimmed.chars().take(250).collect())
}

fn agent_label(tool: &Tool) -> Option<String> {
    let raw = string(&tool.input, &["subagent_type", "agent"]);
    let raw = if raw.trim().is_empty() {
        string(&tool.metadata, &["subagent_type", "agent"])
    } else {
        raw
    };
    bounded_meta_label(raw)
}

pub(in crate::chat) fn is_subagent_name(name: &str) -> bool {
    let trimmed = name.trim();
    let canonical = match trimmed.as_bytes().get(..9) {
        Some(prefix) if prefix.eq_ignore_ascii_case(b"opencode_") => &trimmed[9..],
        _ => trimmed,
    };
    canonical.eq_ignore_ascii_case("task") || canonical.eq_ignore_ascii_case("subagent")
}

impl Display {
    pub(crate) fn is_subagent_name(name: &str) -> bool {
        is_subagent_name(name)
    }

    pub(crate) fn subagent_preview<'a>(
        s: &'a State,
        message: &str,
        tool: &'a Tool,
    ) -> Option<(Option<String>, &'a str, &'a str)> {
        if !is_subagent_name(&tool.name) {
            return None;
        }
        let report = delivery(s, message, tool, &[]).and_then(|d| d.report);
        let out = output(tool, report);
        let result = if out.trim().is_empty() && tool.status == "error" {
            tool.error.as_str()
        } else {
            out
        };
        Some((agent_label(tool), string(&tool.input, &["prompt"]), result))
    }
}

fn model_label_from(value: &serde_json::Value) -> Option<String> {
    if let Some(raw) = value.as_str() {
        return bounded_meta_label(raw);
    }
    if value.is_object() {
        let provider = bounded_meta_label(string(value, &["providerID", "providerId"]));
        let model = bounded_meta_label(string(value, &["modelID", "modelId", "id"]));
        return match (provider, model) {
            (Some(provider), Some(model)) => Some(format!("{provider}/{model}")),
            (Some(provider), None) => Some(provider),
            (None, Some(model)) => Some(model),
            (None, None) => None,
        };
    }
    None
}

fn model_label(tool: &Tool) -> Option<String> {
    model_label_from(&tool.metadata["model"]).or_else(|| model_label_from(&tool.input["model"]))
}

pub(super) fn header_meta(tool: &Tool) -> Option<String> {
    let agent = agent_label(tool);
    let model = model_label(tool);
    let loc = locale();
    let formatted = match (agent.as_deref(), model.as_deref()) {
        (Some(agent), Some(model)) => catalogue::format(
            loc,
            "toolCall.task.meta.agentModel",
            &[("agent", agent), ("model", model)],
        ),
        (Some(agent), None) => {
            catalogue::format(loc, "toolCall.task.meta.agent", &[("agent", agent)])
        }
        (None, Some(model)) => {
            catalogue::format(loc, "toolCall.task.meta.model", &[("model", model)])
        }
        (None, None) => return None,
    };
    Some(formatted.chars().take(250).collect())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn body(
    s: &State,
    message: &str,
    key: &str,
    tool: &Arc<Tool>,
    output: &str,
    report_location: Option<(&str, usize)>,
    output_truncated: bool,
    ancestors: &[&str],
    budget: &mut usize,
    query: Option<Query<'_>>,
    touch: bool,
) -> Option<El> {
    let prompt = string(&tool.input, &["prompt"]);
    let header_meta = header_meta(tool);
    let parent = parent_child(message);
    let preview = crate::launcher::pending_selection(s).is_some();
    let child_id = (!preview && ancestors.len() < MAX_DEPTH)
        .then(|| watched_child(tool))
        .flatten()
        .filter(|id| !ancestors.contains(id));
    let child_steps = child_id.map_or(&[][..], |id| {
        s.transcript_display.children.steps(parent, id)
    });
    let live_truncated =
        child_id.is_some_and(|id| s.transcript_display.children.steps_truncated(parent, id));
    let live_incomplete =
        child_id.is_some_and(|id| s.transcript_display.children.steps_incomplete(parent, id));
    let child_load_error =
        child_id.is_some_and(|id| s.transcript_display.children.load_error(parent, id));
    let child_waiting =
        child_id.is_some_and(|id| s.transcript_display.children.is_waiting(parent, id));
    let visible_live: Vec<(String, Arc<Tool>)> = if child_steps.is_empty() {
        Vec::new()
    } else {
        child_steps
            .iter()
            .filter(|(message, step)| super::visible(s, message, step))
            .cloned()
            .collect()
    };
    let legacy_all = tool.metadata["summary"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    let legacy_count_truncated = legacy_all.len() > STEP_LIMIT;
    let legacy_base = legacy_all.len().saturating_sub(STEP_LIMIT);
    let legacy = if child_steps.is_empty() {
        &legacy_all[legacy_base..]
    } else {
        &[][..]
    };
    let step_count = if child_steps.is_empty() {
        legacy.len()
    } else {
        visible_live.len()
    };
    if prompt.trim().is_empty()
        && step_count == 0
        && !live_truncated
        && !live_incomplete
        && !child_load_error
        && !child_waiting
        && output.trim().is_empty()
        && !output_truncated
        && child_id.is_none()
        && header_meta.is_none()
    {
        return None;
    }
    let owner_parent = ancestors.len().checked_sub(2).map(|i| ancestors[i]);
    let owner_conversation = if let Some(owner_child) = ancestors.last().copied() {
        super::super::document::Conversation::Child {
            parent: owner_parent,
            id: owner_child,
        }
    } else {
        super::super::document::Conversation::Root
    };
    let output_conversation = child_id.map_or(super::super::document::Conversation::None, |id| {
        super::super::document::Conversation::Child { parent, id }
    });
    let prompt_key = format!("{key}-task-prompt");
    let prompt_claims = !prompt.trim().is_empty()
        && query.is_some_and(|q| {
            q.active
                && q.claimed.is_none_or(|c| !c.get())
                && super::super::document::bounded_prose_highlights_for(
                    s,
                    key,
                    &prompt_key,
                    prompt,
                    PANE_LIMIT,
                    owner_conversation,
                    q,
                )
        });
    let mut result = col().full_width().separate(Space::Sm);
    let mut showed_meta = false;
    for (section, label, value, truncated, conversation, section_query) in [
        (
            "prompt",
            "toolCall.task.sections.prompt",
            prompt,
            false,
            owner_conversation,
            query.map(|q| Query {
                active: prompt_claims,
                claimed: None,
                ..q
            }),
        ),
        (
            "output",
            "toolCall.task.sections.output",
            output,
            output_truncated,
            output_conversation,
            query.map(|q| Query {
                active: q.active && !prompt_claims && q.claimed.is_none_or(|c| !c.get()),
                claimed: None,
                ..q
            }),
        ),
    ] {
        if !value.trim().is_empty() || truncated {
            let copy_key = (section == "output" && truncated)
                .then(|| {
                    let parent = parent_child(message)?;
                    let (row_id, part_index) = report_location?;
                    Some(ReportCopyKey {
                        key: format!("copy-{key}-output"),
                        parent: parent.to_owned(),
                        row_id: row_id.to_owned(),
                        part_index,
                        child: child(tool).to_owned(),
                    })
                })
                .flatten();
            let expanded_full = copy_key
                .as_ref()
                .and_then(|k| s.transcript_display.children.loaded_report(k));
            let shown_value = expanded_full.unwrap_or(value);
            let pane_limit = PANE_LIMIT;
            result = result.child(tool_card::task_section_header(
                t(label),
                header_meta.as_deref(),
            ));
            showed_meta = true;
            if !shown_value.trim().is_empty() {
                let pane_key = format!("{key}-task-{section}");
                let clip_key = format!("{pane_key}-pane");
                result = result.child(crate::chat::reading::inner_scroller(
                    super::super::document::clipped_tool_pane(s, &clip_key, true, || {
                        super::super::document::prose_pane_search(
                            s,
                            message,
                            key,
                            pane_key,
                            shown_value,
                            tool.status == "running" && section == "output",
                            pane_limit,
                            conversation,
                            section_query,
                        )
                    }),
                    false,
                ));
            }
            if truncated && expanded_full.is_none() {
                let mut footer =
                    tool_card::CopyFooter::<State>::new().notice(t("toolCall.output.tooLarge"));
                if let Some(copy_key) = copy_key {
                    let expand_key = copy_key.clone();
                    let reveal_key = format!("{key}-task-output");
                    let copy_target = CopyKey::Report(copy_key.clone());
                    let feedback = super::clipboard::copy_feedback(s, &copy_target);
                    let expand_error =
                        (!matches!(feedback, Some(tool_card::CopyFeedback::Failed(_)))
                            && s.transcript_display.children.expand_failed(&copy_key))
                        .then(|| t("sessionList.loadError.retry"));
                    footer = footer
                        .expand_action(
                            format!("expand-{key}-output"),
                            t("messageBlock.hiddenText.showAll"),
                            false,
                            screen::action(&s.input_scope, move |s| {
                                Children::expand_report(s, expand_key.clone());
                                Display::reveal_next(s, &reveal_key);
                            }),
                        )
                        .maybe_expand_error(expand_error)
                        .maybe_feedback(feedback);
                }
                if let Some(el) = footer.build() {
                    result = result.child(el);
                }
            }
        }
    }
    if !showed_meta && let Some(meta) = header_meta.as_deref() {
        result = result.child(tool_card::task_meta_chip(meta));
    }
    if child_load_error && let Some(cid) = child_id {
        let retry_parent = parent.map(str::to_owned);
        let retry_child = cid.to_owned();
        result = result.child(
            layout::action_row()
                .child(text(t("messageSection.loadError.title")).role("status"))
                .child(
                    layout::button(
                        t("messageSection.loadError.reload"),
                        false,
                        screen::action(&s.input_scope, move |s| {
                            Children::retry(s, retry_parent.as_deref(), &retry_child);
                        }),
                    )
                    .key(format!("retry-{key}")),
                ),
        );
    } else if child_waiting && step_count == 0 && !live_truncated && !live_incomplete {
        result = result
            .child(text(t("toolCall.task.sections.steps")).text_role(TextRole::Label))
            .child(text(t("toolCall.status.running")).role("status"));
    }
    if step_count > 0 || live_truncated || live_incomplete {
        result = steps::append_steps(
            s,
            result,
            budget,
            steps::StepsInput {
                key,
                tool,
                ancestors,
                parent,
                child_id,
                child_steps,
                visible_live,
                legacy_all,
                legacy_count_truncated,
                legacy_base,
                legacy,
                step_count,
                live_truncated,
                live_incomplete,
                touch,
            },
        );
    }
    Some(result)
}

pub(in crate::chat) fn watched_child(tool: &Tool) -> Option<&str> {
    let id = child(tool);
    (matches!(tool.status.as_str(), "running" | "completed" | "error")
        && crate::history::valid_id(id))
    .then_some(id)
}

pub(super) fn observe(s: &State, key: &str, parent: Option<&str>, tool: &Tool, card: El) -> El {
    let Some(id) = watched_child(tool) else {
        return card;
    };
    let watch_key = format!("{key}-watch-{id}");
    if crate::launcher::pending_selection(s).is_some() {
        return col()
            .full_width()
            .child(col().full_width().key(watch_key).child(card));
    }
    let lease = s.transcript_display.children.lease(parent, id, key);
    let drawn = s.transcript_display.children.card_rect(&watch_key);
    let clip = s.transcript_display.tool_clock.current_clip();
    let (id, parent, key, scope) = (
        id.to_owned(),
        parent.map(str::to_owned),
        key.to_owned(),
        s.input_scope.clone(),
    );
    let layout_id = id.clone();
    let layout_parent = parent.clone();
    let layout_key = key.clone();
    let layout_scope = scope.clone();
    let layout_lease = lease.clone();
    let layout_drawn = drawn.clone();
    let layout_clip = clip.clone();
    let visible_drawn = drawn.clone();
    let visible_clip = clip;
    // Isolate the observer one layer inside the returned root: `tools::view`,
    // `reading::passage`, and `timeline::watch_block` attach a key, drawn-rect
    // sink, and drawn-layout callback to the root element, which in Rune
    // overwrite prior hooks on the same node.
    let observer = col()
        .full_width()
        .key(watch_key)
        .drawn_rect_into(&drawn)
        .child(card)
        .on_drawn_layout_tx(move |s: &mut State, _, tx| {
            if s.current_scope(&layout_scope) && crate::launcher::pending_selection(s).is_none() {
                let rect = layout_drawn.get();
                if rect[2] > 0.0 && rect[3] > 0.0 {
                    let bounds = s.tool_diff_preferences.history_bounds.get();
                    let in_view =
                        s.transcript_display
                            .tool_clock
                            .rect_in_view(rect, bounds, &layout_clip);
                    Children::demand(
                        s,
                        layout_parent.as_deref(),
                        &layout_id,
                        &layout_key,
                        &layout_lease,
                        in_view,
                    );
                }
            }
            tx.live_only();
        })
        .on_visible(move |s: &mut State, visible, tx| {
            if s.current_scope(&scope) && crate::launcher::pending_selection(s).is_none() {
                let rect = visible_drawn.get();
                // Match the drawn-layout verdict: this callback's `visible` is half-shown and
                // opacity-gated, so a diverging verdict destroys and reloads the child entry
                // in a loop while the card is partially clipped. Geometry decides once the
                // rect is measured.
                let effective = if rect[2] <= 0.0 || rect[3] <= 0.0 {
                    visible
                } else {
                    s.transcript_display.tool_clock.rect_in_view(
                        rect,
                        s.tool_diff_preferences.history_bounds.get(),
                        &visible_clip,
                    )
                };
                Children::demand(s, parent.as_deref(), &id, &key, &lease, effective);
            }
            tx.live_only();
        });
    col().full_width().child(observer)
}
