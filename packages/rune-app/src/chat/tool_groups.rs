use super::{
    actions::Display,
    message_actions::{self, PartTarget},
    reasoning, tools,
};
use crate::{
    State,
    content::{Part, Tool},
    history::Row,
    screen,
    settings::{TranscriptRow, transcript_mode},
    strings::{locale, t},
};
use codenomad_client::search::Kind as SearchKind;
use rune::El;
use rune_theme_codenomad::{catalogue, transcript};
use std::{
    collections::{HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
    rc::Rc,
    sync::Arc,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Exploration,
    Shell,
    Reasoning,
}

fn kind(tool: &Tool) -> Option<Kind> {
    if tool.name.eq_ignore_ascii_case("read")
        || tool.name.eq_ignore_ascii_case("glob")
        || tool.name.eq_ignore_ascii_case("grep")
    {
        Some(Kind::Exploration)
    } else if tool.name.eq_ignore_ascii_case("bash") || tool.name.eq_ignore_ascii_case("shell") {
        Some(Kind::Shell)
    } else {
        None
    }
}

struct Summary {
    key: String,
    keys: Vec<String>,
    members: Vec<PartTarget>,
    message: String,
    kind: Kind,
    count: usize,
    reads: usize,
    duration_ms: u64,
    title: Option<String>,
    completed: bool,
    all_completed: bool,
    running_tools: bool,
    search_hit: bool,
}

struct Run {
    summary: Summary,
    chunks: Vec<(usize, std::ops::Range<usize>)>,
}

pub(super) struct Chunk {
    summary: Rc<Summary>,
    pub(super) end: usize,
    pub(super) first: bool,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct CacheKey {
    groups_revision: u64,
    rows_ptr: usize,
    rows_len: usize,
    first_row: Option<usize>,
    last_row: Option<usize>,
    at_tail: bool,
    visibility_mask: u32,
    revealed_revision: u64,
    search_hit_id: Option<u64>,
    waiting_fingerprint: u64,
}

fn waiting_fingerprint(s: &State) -> u64 {
    let Some(agent) = &s.agent else {
        return 0;
    };
    let mut hasher = DefaultHasher::new();
    let mut infer_websearch = false;
    for req in agent
        .permissions
        .iter()
        .filter(|r| agent.is_own_permission(r))
    {
        if let Some(target) = &req.tool {
            1u8.hash(&mut hasher);
            target.message.hash(&mut hasher);
            target.call.hash(&mut hasher);
        }
    }
    for req in agent.forms.iter().filter(|r| agent.is_own_form(r)) {
        if let Some(target) = &req.tool {
            2u8.hash(&mut hasher);
            target.message.hash(&mut hasher);
            target.call.hash(&mut hasher);
        } else if req.infer_websearch {
            infer_websearch = true;
        }
    }
    infer_websearch.hash(&mut hasher);
    hasher.finish()
}

fn cache_key(s: &State, rows: &[Row], at_tail: bool) -> CacheKey {
    let display = &s.transcript_display;
    CacheKey {
        groups_revision: display.groups_revision(s.revision),
        rows_ptr: rows.as_ptr() as usize,
        rows_len: rows.len(),
        first_row: rows.first().map(|r| Arc::as_ptr(r) as usize),
        last_row: rows.last().map(|r| Arc::as_ptr(r) as usize),
        at_tail,
        visibility_mask: crate::settings::transcript_visibility_mask(s),
        revealed_revision: display.revealed_revision(),
        search_hit_id: display.search_highlight.as_ref().map(|hit| hit.id),
        waiting_fingerprint: waiting_fingerprint(s),
    }
}

#[derive(Default)]
pub(crate) struct Groups {
    chunks: HashMap<(usize, usize), Chunk>,
    waiting: HashMap<String, HashSet<String>>,
    pub(super) waiting_fingerprint: u64,
}

impl Display {
    pub(crate) fn project_groups(&self, s: &State) -> Rc<Groups> {
        Groups::project(s)
    }
}

impl Groups {
    pub(crate) fn project(s: &State) -> Rc<Self> {
        let rows = s.transcript_display.messages.visible(&s.messages);
        let at_tail = !s.history_detached;
        let key = cache_key(s, rows, at_tail);
        if let Some((cached_key, cached)) = s.transcript_display.groups_cache.borrow().as_ref()
            && *cached_key == key
        {
            return cached.clone();
        }
        let projected = Rc::new(Self {
            waiting_fingerprint: key.waiting_fingerprint,
            ..Self::project_with_steps(s, rows, at_tail, None)
        });
        *s.transcript_display.groups_cache.borrow_mut() = Some((key, projected.clone()));
        projected
    }

    pub(super) fn project_preview(s: &State, rows: &[Row]) -> Rc<Self> {
        Rc::new(Self::project_with_steps(s, rows, false, None))
    }

    pub(super) fn project_with_steps(
        s: &State,
        rows: &[Row],
        at_tail: bool,
        override_steps: Option<(usize, usize)>,
    ) -> Self {
        let mut index = Self {
            waiting: waiting(s, if at_tail { rows } else { &[] }),
            ..Self::default()
        };
        let group_tools = transcript_mode(s, TranscriptRow::Groups) != "hidden";
        let show_thinking = super::anchors::reasoning_visible(s);
        let mut run: Option<Run> = None;
        for (row, message) in rows.iter().enumerate() {
            if super::transcript::is_hidden_control_row(message)
                || !super::anchors::context_visible(s, &message.role)
            {
                continue;
            }
            if message.role != "assistant"
                || message.parts.is_empty() && !message.body.trim().is_empty()
            {
                index.finish(run.take(), true);
                continue;
            }
            let parts = message.display_parts();
            if parts.is_empty() {
                continue;
            }
            let steps = override_steps
                .filter(|(target, _)| *target == row)
                .map_or_else(
                    || {
                        s.transcript_display
                            .steps(&format!("parts-gap-{}", message.id))
                    },
                    |(_, steps)| steps,
                );
            let (head, tail) = super::transcript::part_window(parts.len(), steps);
            if !parts.iter().any(|part| match part {
                Part::Text(text) => !text.text.trim().is_empty(),
                Part::Reasoning(fragment) => show_thinking && fragment.visible(),
                Part::Tool(tool) => {
                    index.awaiting(&message.id, &tool.id) || tools::visible(s, &message.id, tool)
                }
                Part::SubagentReport(_)
                | Part::System(_)
                | Part::Shell(_)
                | Part::PriorUsage(_) => false,
                _ => true,
            }) {
                if head < tail {
                    index.finish(run.take(), true);
                }
                continue;
            }
            for (part, content) in parts.iter().enumerate() {
                if part >= head && part < tail {
                    index.finish(run.take(), true);
                    continue;
                }
                match content {
                    Part::PriorUsage(_) => (),
                    Part::Text(text) if text.text.trim().is_empty() => (),
                    Part::Reasoning(fragment) if !fragment.visible() => (),
                    Part::Reasoning(_) if !show_thinking => index.finish(run.take(), true),
                    Part::Reasoning(fragment) => {
                        if run
                            .as_ref()
                            .is_some_and(|run| run.summary.kind != Kind::Reasoning)
                        {
                            index.finish(run.take(), true);
                        }
                        let member = reasoning::block_key(&message.id, fragment.ordinal);
                        let run = run.get_or_insert_with(|| Run {
                            summary: Summary {
                                key: member.clone(),
                                keys: Vec::new(),
                                members: Vec::new(),
                                message: message.id.clone(),
                                kind: Kind::Reasoning,
                                count: 0,
                                reads: 0,
                                duration_ms: 0,
                                title: None,
                                completed: false,
                                all_completed: true,
                                running_tools: false,
                                search_hit: false,
                            },
                            chunks: Vec::new(),
                        });
                        run.summary.keys.push(member);
                        if fragment.part_index.is_some() {
                            run.summary
                                .members
                                .push(message_actions::reasoning_target(&message.id, fragment));
                        }
                        run.summary.count += 1;
                        run.summary.duration_ms = run
                            .summary
                            .duration_ms
                            .saturating_add(reasoning::duration_ms(fragment));
                        run.summary.title = reasoning::extract_title(&fragment.text);
                        run.summary.completed = message.completed;
                        run.summary.all_completed &= message.completed;
                        run.summary.search_hit |= super::search_hit::query(
                            s,
                            &message.id,
                            SearchKind::Reasoning,
                            fragment.part_index,
                        )
                        .is_some_and(|q| q.active);
                        match run.chunks.last_mut() {
                            Some((last, range)) if *last == row => range.end = part + 1,
                            _ => run.chunks.push((row, part..part + 1)),
                        }
                    }
                    Part::Tool(tool) if index.awaiting(&message.id, &tool.id) => {
                        index.finish(run.take(), true)
                    }
                    Part::Tool(tool) if !tools::visible(s, &message.id, tool) => (),
                    Part::Tool(tool) if group_tools && let Some(kind) = kind(tool) => {
                        if run.as_ref().is_some_and(|run| run.summary.kind != kind) {
                            index.finish(run.take(), true);
                        }
                        let member = format!("group-{}", tools::tool_key(&message.id, &tool.id));
                        let run = run.get_or_insert_with(|| Run {
                            summary: Summary {
                                key: member.clone(),
                                keys: Vec::new(),
                                members: Vec::new(),
                                message: message.id.clone(),
                                kind,
                                count: 0,
                                reads: 0,
                                duration_ms: 0,
                                title: None,
                                completed: false,
                                all_completed: true,
                                running_tools: false,
                                search_hit: false,
                            },
                            chunks: Vec::new(),
                        });
                        run.summary.keys.push(member);
                        if tool.part_index.is_some() {
                            run.summary
                                .members
                                .push(message_actions::tool_target(&message.id, &tool.id));
                        }
                        run.summary.count += 1;
                        run.summary.reads += usize::from(tool.name.eq_ignore_ascii_case("read"));
                        run.summary.completed = message.completed;
                        run.summary.all_completed &= message.completed;
                        run.summary.running_tools |= tool.status == "running";
                        run.summary.search_hit |= super::search_hit::query(
                            s,
                            &message.id,
                            SearchKind::Tool,
                            tool.part_index,
                        )
                        .is_some_and(|q| q.active);
                        match run.chunks.last_mut() {
                            Some((last, range)) if *last == row => range.end = part + 1,
                            _ => run.chunks.push((row, part..part + 1)),
                        }
                    }
                    _ => index.finish(run.take(), true),
                }
            }
        }
        index.finish(run, false);
        index
    }

    fn finish(&mut self, run: Option<Run>, closed: bool) {
        let Some(Run {
            mut summary,
            chunks,
        }) = run.filter(|run| match run.summary.kind {
            Kind::Reasoning => run.summary.count > 0,
            Kind::Exploration | Kind::Shell => run.summary.count > 1,
        })
        else {
            return;
        };
        summary.completed |= closed;
        let summary = Rc::new(summary);
        for (i, (row, range)) in chunks.into_iter().enumerate() {
            self.chunks.insert(
                (row, range.start),
                Chunk {
                    summary: summary.clone(),
                    end: range.end,
                    first: i == 0,
                },
            );
        }
    }

    pub(super) fn get(&self, row: usize, start: usize) -> Option<&Chunk> {
        self.chunks.get(&(row, start))
    }

    pub(crate) fn collapsed_tools<'a>(&'a self, s: &State) -> HashMap<&'a str, &'a str> {
        let mut tools = HashMap::new();
        for chunk in self.chunks.values() {
            if !chunk.first || chunk.summary.kind == Kind::Reasoning || chunk.expanded(s) {
                continue;
            }
            for key in &chunk.summary.keys {
                if let Some(tool) = key.strip_prefix("group-") {
                    tools.insert(tool, chunk.summary.key.as_str());
                }
            }
        }
        tools
    }

    pub(super) fn tool_group_keys_for(&self, tool_key: &str) -> Option<&[String]> {
        self.chunks.values().find_map(|chunk| {
            (chunk.first && chunk.summary.kind != Kind::Reasoning && !chunk.summary.search_hit)
                .then_some(chunk.summary.keys.as_slice())
                .filter(|keys| {
                    keys.iter()
                        .any(|key| key.strip_prefix("group-") == Some(tool_key))
                })
        })
    }

    pub(super) fn awaiting(&self, message: &str, call: &str) -> bool {
        self.waiting
            .get(message)
            .is_some_and(|calls| calls.contains(call))
    }

    pub(super) fn collapsed_target(
        &self,
        s: &State,
        row: usize,
        part: usize,
    ) -> Option<(String, String)> {
        let (_, chunk) = self
            .chunks
            .iter()
            .find(|((owner, start), chunk)| *owner == row && *start <= part && part < chunk.end)?;
        (!chunk.expanded(s)).then(|| (chunk.summary.message.clone(), chunk.summary.key.clone()))
    }

    fn chunk_for_part_key(&self, s: &State, message: &str, key: &str) -> Option<&Chunk> {
        if let Some((_, chunk)) = self
            .chunks
            .iter()
            .find(|(_, chunk)| chunk.summary.message == message && chunk.summary.key == key)
        {
            return Some(chunk);
        }
        let rows = s.transcript_display.messages.visible(&s.messages);
        let (row, current) = rows
            .iter()
            .enumerate()
            .rev()
            .find(|(_, row)| row.id == message)?;
        let part = current.parts.iter().position(|part| match part {
            Part::Tool(tool) => {
                tools::visible(s, message, tool) && tools::tool_key(message, &tool.id) == key
            }
            Part::Reasoning(fragment) => {
                fragment.visible() && reasoning::block_key(message, fragment.ordinal) == key
            }
            _ => false,
        })?;
        self.chunks
            .iter()
            .find(|((owner, start), chunk)| *owner == row && *start <= part && part < chunk.end)
            .map(|(_, chunk)| chunk)
    }

    pub(super) fn collapsed_anchor(&self, s: &State, message: &str, key: &str) -> Option<String> {
        let chunk = self.chunk_for_part_key(s, message, key)?;
        (!chunk.expanded(s)).then(|| format!("{}/{}", chunk.summary.message, chunk.summary.key))
    }
}

fn waiting(s: &State, rows: &[Row]) -> HashMap<String, HashSet<String>> {
    if crate::launcher::pending_selection(s).is_some() {
        return HashMap::new();
    }
    let Some(agent) = &s.agent else {
        return HashMap::new();
    };
    let mut waiting: HashMap<String, HashSet<String>> = HashMap::new();
    for target in agent
        .permissions
        .iter()
        .filter(|req| agent.is_own_permission(req))
        .filter_map(|req| req.tool.as_ref())
        .chain(
            agent
                .forms
                .iter()
                .filter(|req| agent.is_own_form(req))
                .filter_map(|req| req.tool.as_ref()),
        )
    {
        waiting
            .entry(target.message.clone())
            .or_default()
            .insert(target.call.clone());
    }
    if let Some((message, call)) = tools::inferred_websearch(s, rows) {
        waiting
            .entry(message.into())
            .or_default()
            .insert(call.into());
    }
    waiting
}

impl Chunk {
    pub(super) fn group_id(&self) -> usize {
        Rc::as_ptr(&self.summary) as usize
    }

    pub(super) fn expanded(&self, s: &State) -> bool {
        let display = &s.transcript_display;
        if self.summary.search_hit {
            let id = display.search_highlight.as_ref().map_or(0, |h| h.id);
            return !display.group_search_collapsed(id, &self.summary.keys);
        }
        let row = match self.summary.kind {
            Kind::Reasoning => TranscriptRow::Thinking,
            Kind::Exploration | Kind::Shell => TranscriptRow::Groups,
        };
        let default = transcript_mode(s, row) == "expanded";
        display
            .group_expanded(&self.summary.keys)
            .unwrap_or(default)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn view<'a>(
        &self,
        s: &State,
        message: &'a str,
        message_completed: bool,
        parts: &[Part],
        start: usize,
        agent_meta: Option<&str>,
        touch: bool,
        marker: &mut impl FnMut(Option<usize>) -> Option<codenomad_client::timeline::Marker<'a>>,
    ) -> Option<El> {
        let summary = &self.summary;
        let expanded = self.expanded(s);
        let search_id = summary
            .search_hit
            .then(|| {
                s.transcript_display
                    .search_highlight
                    .as_ref()
                    .map(|hit| hit.id)
            })
            .flatten();
        if summary.kind == Kind::Reasoning {
            return reasoning::view_chunk(
                s,
                message,
                parts,
                start,
                reasoning::GroupView {
                    key: &summary.key,
                    keys: &summary.keys,
                    members: &summary.members,
                    count: summary.count,
                    duration_ms: summary.duration_ms,
                    title: summary.title.as_deref(),
                    agent_meta,
                    touch,
                    completed: summary.completed,
                    all_completed: summary.all_completed,
                    message_completed,
                    expanded,
                    search_id,
                    first: self.first,
                },
                marker,
            );
        }
        let key = &summary.key;
        if !self.first && !expanded {
            return None;
        }
        let header = self.first.then(|| {
            let toggle = summary.keys.clone();
            let mut header_actions = Vec::new();
            if summary.kind == Kind::Shell && summary.running_tools {
                header_actions.push(
                    transcript::background_button(
                        t("promptInput.background.title"),
                        screen::action(&s.input_scope, |s| {
                            tools::children::Children::background_session(s);
                        }),
                    )
                    .key(format!("background-{key}")),
                );
            }
            let mut group_deleting = false;
            if summary.count > 1
                && summary.completed
                && summary.all_completed
                && summary.members.len() == summary.count
                && message_actions::has_backend(s)
            {
                let members = summary.members.clone();
                let delete_key = format!("delete-{key}");
                let focus_key = delete_key.clone();
                group_deleting = s.transcript_display.messages.pruning_group(&delete_key);
                if message_actions::show_delete_parts(s) || group_deleting {
                    header_actions.push(
                        transcript::delete_button(
                            t(if group_deleting {
                                "messagePart.actions.deleting"
                            } else {
                                "messagePart.actions.delete"
                            }),
                            !message_actions::can_delete_parts(s),
                            group_deleting,
                            screen::action(&s.input_scope, move |s| {
                                message_actions::delete_parts_with_focus(
                                    s,
                                    Some(focus_key.clone()),
                                    members.clone(),
                                );
                            }),
                        )
                        .key(delete_key),
                    );
                }
            }
            let focused_header = s.transcript_display.focused_key().is_some_and(|focused| {
                focused
                    .strip_prefix("toggle-")
                    .or_else(|| focused.strip_prefix("background-"))
                    .or_else(|| focused.strip_prefix("delete-"))
                    .is_some_and(|rest| rest == key.as_str())
            });
            transcript::group_header_with_actions(
                format!("toggle-{key}"),
                None,
                &summary.label(),
                None,
                Vec::new(),
                header_actions,
                tools::reveal_header_actions_global(s, touch) || focused_header || group_deleting,
                summary.running_tools,
                expanded,
                false,
                screen::action(&s.input_scope, move |s| {
                    if let Some(id) = search_id {
                        Display::set_group_search_collapsed(s, id, &toggle, expanded);
                    } else {
                        Display::set_group_expanded(s, &toggle, !expanded);
                    }
                }),
            )
        });
        let expanded_children = if expanded {
            let rtl = catalogue::direction(locale()) == "rtl";
            Some(
                transcript::technical_group_parts(rtl).children(
                    parts
                        .iter()
                        .enumerate()
                        .filter_map(|(offset, part)| match part {
                            Part::Tool(tool) if tools::visible(s, message, tool) => {
                                Some(super::reading::passage(
                                    s,
                                    tools::view(s, message, tool, touch),
                                    message,
                                    tools::tool_key(message, &tool.id),
                                    Some(TranscriptRow::tool(&tool.name)),
                                    marker(Some(start + offset)),
                                ))
                            }
                            _ => None,
                        }),
                ),
            )
        } else {
            None
        };
        let mut body = transcript::technical_group(header, expanded_children);
        if self.first {
            body = super::reading::passage(
                s,
                body,
                message,
                key.clone(),
                Some(TranscriptRow::Groups),
                (!expanded).then(|| marker(Some(start))).flatten(),
            );
        }
        Some(body)
    }
}

impl Summary {
    fn label(&self) -> String {
        let completed = self.completed && !self.running_tools;
        if self.kind == Kind::Shell {
            return catalogue::format(
                locale(),
                if completed {
                    "messageBlock.shell.completed"
                } else {
                    "messageBlock.shell.active"
                },
                &[("count", &self.count.to_string())],
            );
        }
        let details = [("read", self.reads), ("search", self.count - self.reads)]
            .into_iter()
            .filter(|(_, count)| *count > 0)
            .map(|(name, count)| {
                catalogue::format(
                    locale(),
                    &format!(
                        "messageBlock.exploration.{name}.{}",
                        if count == 1 { "one" } else { "other" }
                    ),
                    &[("count", &count.to_string())],
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        catalogue::format(
            locale(),
            if completed {
                "messageBlock.exploration.completed"
            } else {
                "messageBlock.exploration.active"
            },
            &[("tools", &details)],
        )
    }
}

#[cfg(test)]
mod tests;
