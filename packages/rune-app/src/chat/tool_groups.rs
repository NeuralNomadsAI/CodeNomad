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
#[test]
fn audit_chat_prior_turn_usage_does_not_split_adjacent_tools() {
    use serde_json::json;
    let mut s = crate::init();
    crate::settings::fixture_transcript(&mut s, json!({"toolGroupVisibility":"collapsed"}));
    let rows: Vec<Row> = [
        json!({"id":"a","type":"assistant","time":{"completed":1},
            "priorTurnUsage":{"tokens":{"input":10}},
            "content":[{"type":"tool","id":"r","name":"read","state":{"status":"completed"}}]}),
        json!({"id":"b","type":"assistant","time":{"completed":2},
            "content":[{"type":"tool","id":"g","name":"grep","state":{"status":"completed"}}]}),
    ]
    .into_iter()
    .map(|value| crate::history::decode_message(&value).unwrap().into())
    .collect();
    assert_eq!(
        Groups::project_with_steps(&s, &rows, true, None).collapsed_target(&s, 1, 0),
        Some(("a".into(), "group-tool-a:1:r".into()))
    );
}

#[cfg(test)]
#[test]
fn a_pending_tool_stays_out_of_both_collapsed_group_kinds() {
    use serde_json::json;
    crate::platform::block_on(async {
        let mut s = crate::init();
        crate::settings::fixture_transcript(&mut s, json!({"toolGroupVisibility":"collapsed"}));
        let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        let mut agent = crate::agent::Ui::new(crate::agent::start(backend, s.wake.clone()));
        agent.permissions = crate::agent_api::permissions(
            &json!({"data":[{
                "id":"permission","sessionID":"session","action":"read","resources":[],
                "source":{"type":"tool","id":"pending","messageID":"step"}
            }]}),
            "session",
        )
        .unwrap();
        s.agent = Some(agent);
        for name in ["bash", "read"] {
            let content = ["a", "b", "pending", "c", "d"].map(|id| {
                json!({"type":"tool","id":id,"name":name,"state":{"status":"completed","input":{}}})
            });
            let row: Row = crate::history::decode_message(
                &json!({"id":"step","type":"assistant","content":content}),
            )
            .unwrap()
            .into();
            let groups = Groups::project_with_steps(&s, std::slice::from_ref(&row), true, None);
            assert_eq!(
                groups
                    .collapsed_target(&s, 0, 0)
                    .as_ref()
                    .map(|(_, k)| k.as_str()),
                Some("group-tool-step:1:a")
            );
            assert!(groups.collapsed_target(&s, 0, 2).is_none());
            assert_eq!(
                groups
                    .collapsed_target(&s, 0, 4)
                    .as_ref()
                    .map(|(_, k)| k.as_str()),
                Some("group-tool-step:1:c")
            );
        }
    });
}

#[cfg(test)]
#[test]
fn a_hidden_message_with_parts_gap_splits_adjacent_groups() {
    use serde_json::json;
    let mut s = crate::init();
    crate::settings::fixture_transcript(
        &mut s,
        json!({
            "toolGroupVisibility": "collapsed",
            "toolCallExpansionDefaults": {"tools": {"grep": "hidden"}}
        }),
    );
    let hidden_parts: Vec<_> = (0..(super::transcript::PART_LIMIT + 10))
        .map(|i| json!({"type":"tool","id":format!("g{i}"),"name":"grep","state":{"status":"completed","input":{}}}))
        .collect();
    let rows: Vec<Row> = [
        json!({"id":"m0","type":"assistant","content":[
            {"type":"tool","id":"r0","name":"read","state":{"status":"completed","input":{}}}
        ]}),
        json!({"id":"m1","type":"assistant","content":hidden_parts}),
        json!({"id":"m2","type":"assistant","content":[
            {"type":"tool","id":"r1","name":"read","state":{"status":"completed","input":{}}}
        ]}),
    ]
    .into_iter()
    .map(|value| crate::history::decode_message(&value).unwrap().into())
    .collect();

    let groups = Groups::project_with_steps(&s, &rows, true, None);
    assert!(
        groups.collapsed_target(&s, 0, 0).is_none(),
        "visible parts-gap in m1 must break grouping between m0 and m2"
    );
    assert!(
        groups.collapsed_target(&s, 2, 0).is_none(),
        "visible parts-gap in m1 must prevent m2 from continuing m0's group"
    );

    // Positive control: once all hidden parts in m1 are revealed (head >= tail), the gap disappears
    // and the hidden-only message becomes transparent so m0 and m2 group together.
    let revealed = Groups::project_with_steps(&s, &rows, true, Some((1, 1)));
    assert_eq!(
        revealed
            .collapsed_target(&s, 2, 0)
            .as_ref()
            .map(|(m, k)| (m.as_str(), k.as_str())),
        Some(("m0", "group-tool-m0:2:r0"))
    );
}

#[cfg(test)]
#[test]
fn cross_message_technical_groups_collect_all_members_case_insensitively() {
    use serde_json::json;
    let mut s = crate::init();
    crate::settings::fixture_transcript(&mut s, json!({"toolGroupVisibility": "collapsed"}));
    let rows: Vec<Row> = [
        json!({"id":"m0","type":"assistant","time":{"completed":1},"content":[
            {"type":"tool","id":"r0","name":"Read","state":{"status":"completed","input":{}}}
        ]}),
        json!({"id":"m1","type":"assistant","time":{"completed":2},"content":[
            {"type":"tool","id":"g1","name":"GREP","state":{"status":"completed","input":{}}},
            {"type":"tool","id":"s0","name":"Bash","state":{"status":"completed","input":{"command":"ls"}}}
        ]}),
        json!({"id":"m2","type":"assistant","time":{"completed":3},"content":[
            {"type":"tool","id":"s1","name":"shell","state":{"status":"running","input":{"command":"pwd"}}}
        ]}),
    ]
    .into_iter()
    .map(|value| crate::history::decode_message(&value).unwrap().into())
    .collect();
    let groups = Groups::project_with_steps(&s, &rows, true, None);
    let exp = groups.get(0, 0).expect("exploration group across m0/m1");
    assert_eq!(exp.summary.count, 2);
    assert_eq!(exp.summary.reads, 1);
    assert!(exp.summary.all_completed);
    assert_eq!(exp.summary.members.len(), 2);
    assert_eq!(exp.summary.members[0].message_id, "m0");
    assert_eq!(exp.summary.members[1].message_id, "m1");

    let sh = groups.get(1, 1).expect("shell group across m1/m2");
    assert_eq!(sh.summary.count, 2);
    assert!(sh.summary.running_tools);
    assert_eq!(sh.summary.members.len(), 2);
}

#[cfg(test)]
#[test]
fn groups_project_caches_across_neutral_deltas_and_invalidates_on_structural_changes() {
    use codenomad_client::{
        bounded,
        content::{ReasoningEvent, TextEvent},
        transport::Event,
    };
    use serde_json::json;

    let mut s = crate::init();
    crate::settings::fixture_transcript(
        &mut s,
        json!({
            "toolGroupVisibility": "collapsed",
            "showThinkingBlocks": true
        }),
    );
    s.messages = vec![
        crate::history::decode_message(&json!({
            "id": "m0",
            "type": "assistant",
            "content": [
                {"type": "reasoning", "text": "**Investigating**\n\nInitial thought"},
                {"type": "text", "text": "Initial answer"}
            ]
        }))
        .unwrap()
        .into(),
    ];
    let (tx, rx) = bounded(16);
    s.incoming = Some(rx);

    let g0 = Groups::project(&s);
    assert!(
        g0.get(0, 0).is_some(),
        "visible reasoning part must be projected into Groups"
    );
    let g1 = Groups::project(&s);
    assert!(Rc::ptr_eq(&g0, &g1), "repeated calls must reuse Rc<Groups>");

    // Group-neutral streaming deltas (existing non-empty text, same reasoning title & visibility)
    // must keep the cached Rc<Groups> without recomputing.
    tx.try_send(Event::Text(
        "m0".into(),
        TextEvent::Delta {
            ordinal: Some(0),
            text: " more prose".into(),
        },
    ))
    .unwrap();
    tx.try_send(Event::Reasoning(
        "m0".into(),
        ReasoningEvent::Delta {
            ordinal: 0,
            text: " more detail".into(),
        },
    ))
    .unwrap();
    assert!(crate::chat::events::poll_chat(&mut s, 16));
    let g2 = Groups::project(&s);
    assert!(
        Rc::ptr_eq(&g0, &g2),
        "group-neutral streaming deltas must hit the Groups::project cache"
    );

    // Changing transcript visibility settings must invalidate the cache.
    crate::settings::fixture_transcript(
        &mut s,
        json!({
            "toolGroupVisibility": "hidden",
            "showThinkingBlocks": true
        }),
    );
    let g3 = Groups::project(&s);
    assert!(
        !Rc::ptr_eq(&g0, &g3),
        "changing transcript visibility mask must invalidate Groups::project cache"
    );
}

#[cfg(test)]
#[test]
fn manually_expanded_tool_stays_open_when_subsequent_tool_forms_a_group() {
    use rune::{Env, Runtime};
    use serde_json::json;

    let mut s = crate::init();
    crate::settings::fixture_transcript(
        &mut s,
        json!({
            "toolGroupVisibility": "collapsed",
            "toolCallExpansionDefaults": {"preset": "balanced", "tools": {"read": "collapsed"}}
        }),
    );
    let first = crate::history::decode_message(&json!({
        "id": "m0",
        "type": "assistant",
        "content": [
            {
                "type": "tool",
                "id": "r0",
                "name": "read",
                "state": {
                    "status": "completed",
                    "input": {"filePath": "src/lib.rs"},
                    "content": [{"type": "text", "text": "FIRST_TOOL_BODY"}]
                }
            }
        ]
    }))
    .unwrap();
    s.phase = crate::Phase::Streaming;
    s.messages.push(first.into());

    let mut rt = Runtime::new(
        s,
        |s, _| {
            crate::strings::with_locale("en", || {
                rune::col()
                    .children((0..s.messages.len()).map(|i| super::transcript::message(s, i)))
            })
        },
        (960.0, 800.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.02);

    // Single tool starts collapsed standalone.
    assert!(rt.find("toggle-group-tool-m0:2:r0").is_none());
    let (x, y) = rt
        .find("toggle-tool-m0:2:r0")
        .expect("standalone read card");
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("FIRST_TOOL_BODY")
    );

    // Manually expand the standalone tool.
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("FIRST_TOOL_BODY"),
        "standalone tool must expand on click"
    );

    // A second consecutive read tool arrives in the next assistant step, forming a group.
    rt.update(|s, _| {
        let second = crate::history::decode_message(&json!({
            "id": "m1",
            "type": "assistant",
            "content": [
                {
                    "type": "tool",
                    "id": "r1",
                    "name": "read",
                    "state": {
                        "status": "completed",
                        "input": {"filePath": "src/main.rs"},
                        "content": [{"type": "text", "text": "SECOND_TOOL_BODY"}]
                    }
                }
            ]
        }))
        .unwrap();
        s.messages.push(second.into());
        s.revision += 1;
    });
    rt.frame(0.02);

    // The newly formed group must stay expanded so the manually opened first tool remains visible,
    // while the newly arrived second tool stays collapsed by default.
    assert!(rt.find("toggle-group-tool-m0:2:r0").is_some());
    assert!(rt.find("toggle-tool-m0:2:r0").is_some());
    assert!(rt.find("toggle-tool-m1:2:r1").is_some());
    let tree = rt.accessibility_json().to_string();
    assert!(
        tree.contains("FIRST_TOOL_BODY"),
        "manually expanded tool must not collapse when a second tool forms a group"
    );
    assert!(
        !tree.contains("SECOND_TOOL_BODY"),
        "newly grouped sibling must keep its default collapsed state"
    );

    // Collapsing the inner tool card right after auto-opening (before any click on the group
    // header) must keep the outer group expanded so the sibling remains visible.
    let (tx, ty) = rt.find("toggle-tool-m0:2:r0").unwrap();
    rt.pointer_down(tx, ty);
    rt.pointer_up(tx, ty);
    rt.frame(0.02);
    assert!(
        rt.find("toggle-tool-m0:2:r0").is_some() && rt.find("toggle-tool-m1:2:r1").is_some(),
        "collapsing an inner tool card before toggling the group header must keep the outer group expanded"
    );
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("FIRST_TOOL_BODY"),
        "inner tool card body must collapse when toggled"
    );

    // Re-expand the inner tool card, then explicitly collapse the group header: group collapse
    // must override earlier member expansion.
    let (tx, ty) = rt.find("toggle-tool-m0:2:r0").unwrap();
    rt.pointer_down(tx, ty);
    rt.pointer_up(tx, ty);
    rt.frame(0.02);
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("FIRST_TOOL_BODY")
    );
    let (gx, gy) = rt.find("toggle-group-tool-m0:2:r0").unwrap();
    rt.pointer_down(gx, gy);
    rt.pointer_up(gx, gy);
    rt.frame(0.02);
    assert!(
        rt.find("toggle-tool-m0:2:r0").is_none(),
        "explicit group collapse must win over earlier member tool expansion"
    );

    // Re-expanding the group and collapsing the inner tool card must still keep the group open.
    let (gx, gy) = rt.find("toggle-group-tool-m0:2:r0").unwrap();
    rt.pointer_down(gx, gy);
    rt.pointer_up(gx, gy);
    rt.frame(0.02);
    let (tx, ty) = rt.find("toggle-tool-m0:2:r0").unwrap();
    rt.pointer_down(tx, ty);
    rt.pointer_up(tx, ty);
    rt.frame(0.02);
    assert!(
        rt.find("toggle-tool-m0:2:r0").is_some() && rt.find("toggle-tool-m1:2:r1").is_some(),
        "collapsing an inner tool card must keep the outer group expanded"
    );
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("FIRST_TOOL_BODY"),
        "inner tool card body must collapse when toggled"
    );
}

#[cfg(test)]
#[test]
fn collapsed_standalone_tool_stays_collapsed_when_subsequent_tool_forms_a_group() {
    use serde_json::json;

    let mut s = crate::init();
    crate::settings::fixture_transcript(&mut s, json!({"toolGroupVisibility": "collapsed"}));
    s.messages.push(
        crate::history::decode_message(&json!({
            "id": "m0",
            "type": "assistant",
            "content": [
                {"type": "tool", "id": "r0", "name": "read", "state": {"status": "completed", "input": {"filePath": "a.rs"}}}
            ]
        }))
        .unwrap()
        .into(),
    );
    let key = tools::tool_key("m0", "r0");
    Display::set_expanded(&mut s, &key, true);
    Display::set_expanded(&mut s, &key, false);

    s.messages.push(
        crate::history::decode_message(&json!({
            "id": "m1",
            "type": "assistant",
            "content": [
                {"type": "tool", "id": "r1", "name": "read", "state": {"status": "completed", "input": {"filePath": "b.rs"}}}
            ]
        }))
        .unwrap()
        .into(),
    );
    s.revision += 1;
    let groups = Groups::project(&s);
    let chunk = groups.get(0, 0).expect("exploration group");
    assert!(
        !chunk.expanded(&s),
        "closing a standalone tool before a second tool arrives must leave the new group collapsed"
    );
}

#[cfg(test)]
#[test]
fn collapsing_inner_card_in_default_expanded_group_keeps_group_open() {
    use serde_json::json;

    let mut s = crate::init();
    crate::settings::fixture_transcript(&mut s, json!({"toolGroupVisibility": "expanded"}));
    s.messages.push(
        crate::history::decode_message(&json!({
            "id": "m0",
            "type": "assistant",
            "content": [
                {"type": "tool", "id": "b0", "name": "bash", "state": {"status": "completed", "input": {"command": "ls"}}},
                {"type": "tool", "id": "b1", "name": "bash", "state": {"status": "completed", "input": {"command": "pwd"}}}
            ]
        }))
        .unwrap()
        .into(),
    );
    let groups = Groups::project(&s);
    let chunk = groups.get(0, 0).expect("shell group");
    assert!(chunk.expanded(&s));

    Display::set_expanded(&mut s, &tools::tool_key("m0", "b0"), false);
    let b1 = tools::tool_key("m0", "b1");
    Display::set_expanded(&mut s, &b1, true);
    Display::set_expanded(&mut s, &b1, false);
    assert!(
        chunk.expanded(&s),
        "collapsing a member tool must not collapse a default-expanded group"
    );

    crate::settings::fixture_transcript(&mut s, json!({"toolGroupVisibility": "collapsed"}));
    assert!(
        !chunk.expanded(&s),
        "opening and closing a member inside a default-expanded group must not pin the group open"
    );
}

#[cfg(test)]
#[test]
fn toggling_inner_card_during_search_hit_does_not_pin_collapsed_group_open() {
    use codenomad_client::search::Hit;
    use serde_json::json;

    let mut s = crate::init();
    crate::settings::fixture_transcript(&mut s, json!({"toolGroupVisibility": "collapsed"}));
    s.messages.push(
        crate::history::decode_message(&json!({
            "id": "m0",
            "type": "assistant",
            "content": [
                {"type": "tool", "id": "r0", "name": "read", "state": {"status": "completed", "input": {"filePath": "a.rs"}}},
                {"type": "tool", "id": "r1", "name": "read", "state": {"status": "completed", "input": {"filePath": "b.rs"}}}
            ]
        }))
        .unwrap()
        .into(),
    );

    let r0 = tools::tool_key("m0", "r0");
    let r1 = tools::tool_key("m0", "r1");
    let group_keys = vec![format!("group-{r0}"), format!("group-{r1}")];
    Display::set_group_expanded(&mut s, &group_keys, false);

    s.transcript_display.search_highlight = Some(crate::chat::search_hit::SearchHit::new(
        &Hit {
            session: "s1".into(),
            message: "m0".into(),
            role: "assistant".into(),
            kind: SearchKind::Tool,
            part: 0,
            excerpt: "a.rs".into(),
        },
        "a.rs",
        false,
    ));
    s.revision += 1;

    let during_search = Groups::project(&s);
    assert!(
        during_search
            .get(0, 0)
            .expect("group during search")
            .expanded(&s),
        "search hit must temporarily reveal the collapsed group"
    );

    // Open and close a sibling card while search holds the group open.
    Display::set_expanded(&mut s, &r1, true);
    Display::set_expanded(&mut s, &r1, false);

    // Clearing the search highlight must return the group to its collapsed state.
    s.transcript_display.search_highlight = None;
    s.revision += 1;
    let after_search = Groups::project(&s);
    assert!(
        !after_search
            .get(0, 0)
            .expect("group after search")
            .expanded(&s),
        "toggling a sibling card during search must not pin a collapsed group open"
    );
}

#[cfg(test)]
#[test]
fn tool_group_actions_reveal_at_rest_below_narrow_breakpoint() {
    use rune::{Env, Runtime};
    use rune_theme_codenomad::layout::Layout;
    use serde_json::json;

    let make_state = || {
        let mut s = crate::init();
        let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        s.transcript_display.messages.bind(backend);
        s.phase = crate::Phase::Ready;
        crate::settings::fixture_transcript(&mut s, json!({"toolGroupVisibility": "collapsed"}));
        s.messages = vec![
            crate::history::decode_message(&json!({
                "id": "m0",
                "type": "assistant",
                "time": {"completed": 10},
                "content": [
                    {"type": "tool", "id": "r0", "name": "read", "state": {"status": "completed"}},
                    {"type": "tool", "id": "g0", "name": "grep", "state": {"status": "completed"}}
                ]
            }))
            .unwrap()
            .into(),
        ];
        s
    };
    let delete_key = format!("delete-group-{}", tools::tool_key("m0", "r0"));
    let parent_opacity = |rt: &Runtime<State>| {
        let elements = rt.elements();
        let btn = elements
            .iter()
            .find(|el| el.key.as_deref() == Some(delete_key.as_str()))
            .unwrap_or_else(|| panic!("missing group delete button {delete_key}"));
        let parent = btn.path.rsplit_once('/').map(|(p, _)| p).unwrap_or("");
        elements
            .iter()
            .find(|el| el.path == parent)
            .expect("missing group action container")
            .opacity
    };
    let render = |s: &State, cx: &mut rune::Cx<State>| {
        crate::strings::with_locale("en", || {
            crate::settings::render(s, cx, |cx| {
                crate::shell::view(s, cx, |s, _| {
                    rune::col()
                        .full_width()
                        .child(super::transcript::message(s, 0))
                })
            })
        })
    };

    let mut wide = Runtime::new(make_state(), render, (1280.0, 320.0), Env::new(true, 1.0));
    wide.frame(0.0);
    wide.frame(0.0);
    wide.pointer_move(1200.0, 300.0);
    wide.frame(0.0);
    assert!(wide.state.shell.width() >= crate::shell::breakpoints::NARROW_VIEWPORT);
    assert_eq!(
        parent_opacity(&wide),
        0.0,
        "desktop tool-group actions stay hidden at rest"
    );

    let mut narrow = Runtime::new(make_state(), render, (390.0, 640.0), Env::new(true, 1.0));
    narrow.frame(0.0);
    narrow.frame(0.0);
    narrow.pointer_move(380.0, 620.0);
    narrow.frame(0.0);
    assert!(crate::shell::breakpoints::is_narrow_viewport(
        narrow.state.shell.width()
    ));
    assert_eq!(
        parent_opacity(&narrow),
        1.0,
        "narrow layout must reveal tool-group actions at rest"
    );
}
