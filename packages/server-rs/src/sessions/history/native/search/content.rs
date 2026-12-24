//! A stored message as search reads it: the rows `message-storage.ts` accepts, merged, and the
//! texts `history-content.ts` takes from them.
use super::super::{
    js::{Js, parse},
    project::ReadError,
    window_rows::{ReconstructOutcome, each_part, sqlite_json_valid},
};
use rusqlite::{Connection, Statement};
use std::{borrow::Cow, cell::Cell};

/// Parsed size allowed for one message, its split parts included.
const MESSAGE_DOM_BYTES: usize = 32 * 1024 * 1024;

/// The stored texts of one message.
pub(in super::super) struct Stored<'a> {
    envelope: Cow<'a, str>,
    /// Type, call ID and text of each `session_part` row.
    parts: Vec<(String, Option<String>, String)>,
    scrubbed: bool,
}

/// What stands in for unpaired surrogates, which `serde_json` refuses.
type Scrub = fn(&str) -> Option<String>;

fn scrubbed_text<'a>(scrub: Scrub, text: &'a str, scrubbed: &mut bool) -> Cow<'a, str> {
    match scrub(text) {
        Some(clean) => {
            *scrubbed = true;
            Cow::Owned(clean)
        }
        None => Cow::Borrowed(text),
    }
}

impl<'a> Stored<'a> {
    /// `None` where the plugin reads no data: split rows it rejects.
    pub(in super::super) fn read(
        parts: Option<&mut Statement<'_>>,
        session: &str,
        kind: &str,
        id: &str,
        data: &'a str,
        scrub: Scrub,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Option<Self>, ReadError> {
        let mut scrubbed = false;
        let envelope = scrubbed_text(scrub, data, &mut scrubbed);
        let mut found = Vec::new();
        if let Some(stmt) = parts {
            let walked = each_part(stmt, session, kind, id, cancelled, &mut |kind, call, text| {
                found.push((
                    kind.to_owned(),
                    call.map(str::to_owned),
                    scrubbed_text(scrub, text, &mut scrubbed).into_owned(),
                ));
                Ok(())
            });
            match walked {
                Ok(()) => {}
                Err(ReconstructOutcome::Conflict) => return Ok(None),
                Err(ReconstructOutcome::Cancelled) => return Err(ReadError::Cancelled),
                Err(ReconstructOutcome::Fallback(cause)) => return Err(ReadError::Fallback(cause)),
                Err(ReconstructOutcome::Ok { .. }) => return Err(ReadError::Fallback("search_part_walk")),
            }
        }
        Ok(Some(Self { envelope, parts: found, scrubbed }))
    }

    pub(super) fn split(&self) -> bool {
        !self.parts.is_empty()
    }

    /// The stored text of the message row, without its split parts.
    pub(super) fn envelope(&self) -> &str {
        &self.envelope
    }

    /// The message as one value, split parts before the inline tail. `None` where the plugin
    /// reads no data.
    pub(in super::super) fn value<'s>(&'s self, conn: &Connection) -> Result<Option<Js<'s>>, ReadError> {
        self.value_within(conn, MESSAGE_DOM_BYTES)
    }

    /// [`Self::value`] with a parsed size of `budget`.
    pub(in super::super) fn value_within<'s>(
        &'s self,
        conn: &Connection,
        budget: usize,
    ) -> Result<Option<Js<'s>>, ReadError> {
        let budget = Cell::new(budget);
        let read = |text: &'s str| match parse(text, &budget) {
            Some(value) => Ok(Some(value)),
            None => match sqlite_json_valid(conn, text) {
                Ok(false) => Ok(None),
                _ => Err(ReadError::Fallback("search_json_parse")),
            },
        };
        let Some(mut message) = read(&self.envelope)? else { return Ok(None) };
        if self.parts.is_empty() {
            return Ok(Some(message));
        }
        let mut merged = Vec::with_capacity(self.parts.len());
        for (kind, call, text) in &self.parts {
            let Some(part) = read(text)? else { return Ok(None) };
            if part.get("type").and_then(Js::str) != Some(kind) {
                return Ok(None);
            }
            let id = part.get("id").and_then(Js::str);
            if (kind == "tool" && (id.is_none() || call.as_deref() != id)) || (kind != "tool" && call.is_some()) {
                return Ok(None);
            }
            merged.push(part);
        }
        let Js::Obj(entries) = &mut message else { return Ok(None) };
        let Some((_, Js::Arr(tail))) = entries.iter_mut().find(|(key, _)| key == "content") else { return Ok(None) };
        if tail.iter().any(|part| !matches!(part, Js::Obj(_))) {
            return Ok(None);
        }
        merged.append(tail);
        *tail = merged;
        Ok(Some(message))
    }

    /// Whether `text` could differ from the plugin's because a surrogate was replaced.
    pub(super) fn altered(&self, text: &str) -> bool {
        self.scrubbed && text.contains('\u{fffd}')
    }
}

/// One position of a message's content.
pub(super) enum Item<'v, 'a> {
    Part(&'v Js<'a>),
    Flat(&'v str),
    Hidden,
}

impl Item<'_, '_> {
    pub(super) fn kind(&self) -> Option<&str> {
        match self {
            Self::Part(part) => part.get("type").and_then(Js::str),
            Self::Flat(_) => Some("text"),
            Self::Hidden => None,
        }
    }
}

/// `historyContent`; `projected` reads as through `textProjection`. `None` where the plugin
/// throws or projects no data.
pub(super) fn items<'v, 'a>(data: &'v Js<'a>, role: &str, projected: bool) -> Option<Vec<Item<'v, 'a>>> {
    if !matches!(data, Js::Obj(_)) && (projected || !matches!(data, Js::Arr(_))) {
        return None;
    }
    let content = match data.get("content") {
        Some(Js::Arr(content)) => Some(content),
        _ => None,
    };
    if role == "assistant" {
        let content = content?;
        let done = data.get("time").and_then(|time| time.get("completed")).is_some_and(|at| !matches!(at, Js::Null));
        // The SQL projection drops any flag that is not null, false or zero.
        let set = |flag: Option<&Js>| {
            flag.is_some_and(|flag| match flag {
                Js::Null | Js::Bool(false) => false,
                Js::Num(value) => *value != 0.0,
                other => projected || other.truthy(),
            })
        };
        let hidden = |part: &Js| {
            done && part.get("type").and_then(Js::str) == Some("text")
                && (set(part.get("synthetic")) || set(part.get("ignored")))
        };
        return Some(content.iter().map(|part| if hidden(part) { Item::Hidden } else { Item::Part(part) }).collect());
    }
    if let Some(content) = content {
        return Some(content.iter().map(Item::Part).collect());
    }
    let fields = [
        data.get("text"),
        data.get("summary"),
        data.get("command"),
        data.get("output").and_then(|output| output.get("output")),
        data.get("description").filter(|_| role == "system"),
        data.get("error").and_then(|error| error.get("message")).filter(|_| role == "compaction"),
    ];
    Some(fields.into_iter().filter_map(|field| field.and_then(Js::str)).map(Item::Flat).collect())
}

/// One searchable text: the content position, its kind and the text.
pub(super) struct Source<'v> {
    pub(super) index: usize,
    pub(super) kind: &'static str,
    pub(super) text: Cow<'v, str>,
}

fn list<'v, 'a>(value: Option<&'v Js<'a>>) -> &'v [Js<'a>] {
    match value {
        Some(Js::Arr(items)) => items,
        _ => &[],
    }
}

/// `historyTexts`, in the plugin's order. `visit` returns false to stop.
pub(super) fn texts<'v>(
    stored: &Stored<'_>,
    items: &[Item<'v, '_>],
    technical: bool,
    visit: &mut dyn FnMut(Source<'v>) -> bool,
) -> Result<(), ReadError> {
    for (index, item) in items.iter().enumerate() {
        let kind = match item.kind() {
            Some("text") => "text",
            Some("tool") if technical => "tool",
            Some("reasoning") if technical => "reasoning",
            _ => continue,
        };
        let mut emit = |text: Cow<'v, str>| visit(Source { index, kind, text });
        let part = match item {
            Item::Flat(text) => {
                if !emit(Cow::Borrowed(*text)) {
                    return Ok(());
                }
                continue;
            }
            Item::Part(part) => *part,
            Item::Hidden => continue,
        };
        if kind != "tool" {
            if let Some(text) = part.get("text").and_then(Js::str)
                && !emit(Cow::Borrowed(text))
            {
                return Ok(());
            }
            continue;
        }
        let state = part.get("state");
        let field = |name: &str| state.and_then(|state| state.get(name));
        for name in ["tool", "name"] {
            if let Some(text) = part.get(name).and_then(Js::str)
                && !emit(Cow::Borrowed(text))
            {
                return Ok(());
            }
        }
        let input = part.get("input").filter(|input| !matches!(input, Js::Null)).or_else(|| field("input"));
        if let Some(input) = input {
            let mut written = String::new();
            input.stringify(&mut written);
            if stored.altered(&written) {
                return Err(ReadError::Fallback("search_surrogate"));
            }
            if !emit(Cow::Owned(written)) {
                return Ok(());
            }
        }
        let error = field("error");
        let error = error
            .and_then(|error| error.get("message"))
            .filter(|message| !matches!(message, Js::Null))
            .or(error)
            .and_then(Js::str);
        let output = list(field("content"))
            .iter()
            .filter(|item| item.get("type").and_then(Js::str) == Some("text"))
            .filter_map(|item| item.get("text").and_then(Js::str));
        let metadata = field("metadata");
        let diff = metadata.and_then(|metadata| metadata.get("diff")).and_then(Js::str);
        let patches = list(metadata.and_then(|metadata| metadata.get("files")))
            .iter()
            .filter_map(|file| file.get("patch").and_then(Js::str));
        for text in error.into_iter().chain(output).chain(diff).chain(patches) {
            if !emit(Cow::Borrowed(text)) {
                return Ok(());
            }
        }
    }
    Ok(())
}
