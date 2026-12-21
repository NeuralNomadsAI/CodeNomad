use super::{
    Item, Picker,
    lookup::{Lookup, Read},
    replace,
};
use crate::{backend::Backend, platform::reads::Reads};
use codenomad_client::prompt_catalogue::Named;
use rune::{Waker, edit::TextEdit};
use std::ops::Range;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::composer) enum CommandOrigin {
    Builtin,
    Custom,
}

pub(super) struct Intent {
    name: String,
    origin: CommandOrigin,
}

#[derive(Default)]
struct Route<'a> {
    custom: Option<(&'a str, &'a str)>,
    blocked: bool,
}

#[derive(Default)]
pub(super) struct Commands {
    pub(super) items: Vec<Item>,
    pub(super) read: Option<Read>,
    pub(super) dirty: bool,
    loaded: bool,
    failed: bool,
    pub(super) intent: Option<Intent>,
}

impl Commands {
    pub(super) fn loading(&self) -> bool {
        self.read.is_some()
    }

    pub(super) fn error(&self) -> bool {
        self.failed
    }

    pub(super) fn poll(&mut self, backend: Option<&Backend>, reads: &Reads, wake: &Waker) -> bool {
        let Some(reply) = Read::take(&mut self.read) else {
            return false;
        };
        if std::mem::take(&mut self.dirty) {
            self.refresh(backend, reads, wake);
        } else {
            self.loaded = true;
            self.failed = reply.error;
            if !reply.error {
                self.items = reply.items;
            }
        }
        true
    }

    pub(super) fn retain_intent(&mut self, text: &str) {
        let name = parts(text).map(|(name, _)| name);
        if self.intent.as_ref().map(|intent| intent.name.as_str()) != name {
            self.intent = name
                .filter(|&name| {
                    name != "btw"
                        && super::super::slash_builtin::is_builtin_name(name)
                        && self.known(name)
                })
                .map(Intent::custom);
        }
    }

    fn known(&self, name: &str) -> bool {
        self.items.iter().any(|command| command.label() == name)
    }

    pub(super) fn choose(&mut self, edit: &mut TextEdit, mut range: Range<usize>, command: &Named) {
        self.intent = Some(Intent {
            name: command.name.clone(),
            origin: if command.id.strip_prefix("builtin:") == Some(command.name.as_str()) {
                CommandOrigin::Builtin
            } else {
                CommandOrigin::Custom
            },
        });
        // Reuse a literal argument separator, keeping the caret just after it.
        if edit.text[range.end..].starts_with(' ') {
            range.end += 1;
        }
        replace(edit, range, &format!("/{} ", command.name));
    }

    fn selected_origin(&self, name: &str) -> Option<CommandOrigin> {
        self.intent
            .as_ref()
            .filter(|intent| intent.name == name)
            .map(|intent| intent.origin)
    }

    fn route<'a>(&self, text: &'a str) -> Route<'a> {
        let Some((name, args)) = parts(text) else {
            return Route::default();
        };
        let origin = self.selected_origin(name);
        let available = self.known(name);
        if name == "btw"
            || (args.is_empty()
                && super::super::slash_builtin::is_builtin_name(name)
                && origin.map_or(!available, |origin| origin == CommandOrigin::Builtin))
        {
            return Route::default();
        }
        // A missing custom selection must still bypass the local handler while admission waits.
        let selected = available || origin == Some(CommandOrigin::Custom);
        Route {
            custom: selected.then_some((name, args)),
            blocked: self.loading() || self.error() || (selected && !available),
        }
    }

    fn refresh(&mut self, backend: Option<&Backend>, reads: &Reads, wake: &Waker) {
        if self.read.is_none()
            && let Some(backend) = backend
        {
            self.read = Some(Read::start(backend, None, Lookup::Commands, reads, wake));
        }
    }
}

impl Intent {
    fn custom(name: &str) -> Self {
        Self {
            name: name.into(),
            origin: CommandOrigin::Custom,
        }
    }
}

impl Picker {
    pub(in crate::composer) fn command_origin(&self, text: &str) -> Option<CommandOrigin> {
        let (name, _) = parts(text)?;
        self.commands.selected_origin(name)
    }

    pub(in crate::composer) fn restore_command(
        &mut self,
        text: &str,
        origin: Option<CommandOrigin>,
    ) {
        self.commands.intent = origin.and_then(|origin| {
            let (name, _) = parts(text)?;
            Some(Intent {
                name: name.into(),
                origin,
            })
        });
    }

    pub fn remember_command(&mut self, name: &str) {
        self.commands.intent = Some(Intent::custom(name));
    }

    pub fn selected_command<'a>(&self, text: &'a str) -> Option<(&'a str, &'a str)> {
        self.commands.route(text).custom
    }

    pub fn commands_settled(&self) -> bool {
        self.commands.loaded && !self.commands.loading()
    }

    pub fn command_pending(&self, text: &str) -> bool {
        self.commands.route(text).blocked
    }

    pub fn command_unavailable(&self, text: &str) -> bool {
        !self.commands.loading() && self.command_pending(text)
    }

    pub fn refresh_commands(&mut self, reads: &Reads, wake: &Waker) {
        self.commands.refresh(self.backend.as_ref(), reads, wake);
    }

    pub fn reconnect_commands(&mut self, reads: &Reads, wake: &Waker) {
        if std::mem::take(&mut self.skip_initial_command_refresh) {
            return;
        }
        self.commands.read = None;
        self.commands.dirty = false;
        self.refresh_commands(reads, wake);
    }

    pub fn commands_changed(&mut self, reads: &Reads, wake: &Waker) {
        if self.commands.loading() {
            self.commands.dirty = true;
        } else {
            self.refresh_commands(reads, wake);
        }
    }
}

pub(in crate::composer) fn parts(text: &str) -> Option<(&str, &str)> {
    use super::super::tokens::whitespace;
    let text = text.trim_matches(whitespace).strip_prefix('/')?;
    let (name, args) = text.split_once(' ').unwrap_or((text, ""));
    Some((name, args.trim_start_matches(whitespace)))
}
