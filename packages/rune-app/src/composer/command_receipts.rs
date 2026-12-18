use super::recall::Project;
use crate::{State, transport::PromptOutcome};
use std::collections::{HashMap, HashSet};

const MAX_UNCONFIRMED: usize = 100;

pub(super) type Target = (Project, String);

#[derive(Clone)]
pub(crate) enum CommandKind {
    Slash { name: String, args: String },
    Shell { command: String },
}

#[derive(Clone)]
pub(crate) struct CommandAttempt {
    pub(super) target: Target,
    pub(super) kind: CommandKind,
}

struct Held {
    attempt: CommandAttempt,
    unconfirmed: bool,
    observed: bool,
    departed_post: bool,
    closing: Option<codenomad_client::Receiver<crate::transport::Event>>,
}

#[derive(Default)]
pub(crate) struct CommandReceipts {
    held: HashMap<String, Held>,
    in_flight: HashSet<String>,
}

impl CommandReceipts {
    pub(super) fn full(&self) -> bool {
        self.held.len().saturating_add(self.in_flight.len()) >= MAX_UNCONFIRMED
    }

    pub(super) fn reserve(&mut self, id: String) -> bool {
        if self.full() {
            return false;
        }
        self.in_flight.insert(id);
        true
    }

    pub(super) fn reserve_shell(&mut self, id: String, attempt: CommandAttempt) -> bool {
        if self.full() {
            return false;
        }
        self.held.insert(
            id,
            Held {
                attempt,
                unconfirmed: false,
                observed: false,
                departed_post: false,
                closing: None,
            },
        );
        true
    }

    pub(super) fn release_in_flight(&mut self, id: &str) {
        self.in_flight.remove(id);
        if self.held.get(id).is_some_and(|held| !held.unconfirmed) {
            self.held.remove(id);
        }
    }

    pub(super) fn hold(&mut self, id: String, attempt: CommandAttempt) {
        self.in_flight.remove(&id);
        self.held.insert(
            id,
            Held {
                attempt,
                unconfirmed: true,
                observed: false,
                departed_post: false,
                closing: None,
            },
        );
    }

    pub(super) fn target_matches(&self, id: &str, target: Option<&Target>) -> bool {
        target.is_some_and(|active| {
            self.held.get(id).is_some_and(|held| {
                held.attempt.target == *active
                    && matches!(held.attempt.kind, CommandKind::Shell { .. })
            })
        })
    }

    pub(super) fn has_attempt(&self, id: &str) -> bool {
        self.held.contains_key(id) || self.in_flight.contains(id)
    }

    pub(super) fn settle(
        &mut self,
        id: &str,
        outcome: &PromptOutcome,
        messages: &[crate::history::Row],
        target_matches: bool,
    ) -> bool {
        self.in_flight.remove(id);
        let is_shell = self
            .held
            .get(id)
            .is_some_and(|held| matches!(held.attempt.kind, CommandKind::Shell { .. }));
        let observed = is_shell
            && (self.held.get(id).is_some_and(|held| held.observed)
                || target_matches
                    && messages
                        .iter()
                        .any(|row| row.role == "shell" && row.id == id));
        if matches!(outcome, PromptOutcome::Unconfirmed) {
            if observed {
                self.held.remove(id);
                return true;
            }
            if let Some(held) = self.held.get_mut(id) {
                held.unconfirmed = true;
            }
            return false;
        }
        self.held.remove(id);
        observed
    }

    pub(super) fn confirmed_shells<'a>(
        &'a self,
        target: Option<&Target>,
        messages: &[crate::history::Row],
    ) -> Vec<&'a str> {
        self.held
            .iter()
            .filter_map(|(id, held)| {
                (!held.observed
                    && target == Some(&held.attempt.target)
                    && matches!(held.attempt.kind, CommandKind::Shell { .. })
                    && messages
                        .iter()
                        .any(|row| row.role == "shell" && row.id == *id))
                .then_some(id.as_str())
            })
            .collect()
    }

    pub(super) fn confirm_shell(&mut self, id: &str) {
        if let Some(held) = self.held.get_mut(id)
            && matches!(held.attempt.kind, CommandKind::Shell { .. })
        {
            if held.unconfirmed && !held.departed_post {
                self.held.remove(id);
            } else {
                held.observed = true;
            }
        }
    }

    pub(crate) fn awaiting_departed_post(&mut self, id: &str) {
        if let Some(held) = self.held.get_mut(id) {
            held.departed_post = true;
        }
    }

    pub(crate) fn departed_post_settled(&mut self, id: &str) -> bool {
        let Some(held) = self.held.get_mut(id) else {
            return false;
        };
        held.departed_post = false;
        held.observed
    }

    pub(crate) fn retain_closed_shell(
        &mut self,
        id: &str,
        incoming: Option<codenomad_client::Receiver<crate::transport::Event>>,
    ) {
        if let Some(incoming) = incoming {
            if let Some(held) = self.held.get_mut(id) {
                held.unconfirmed = false;
                held.observed = true;
                held.closing = Some(incoming);
            }
        } else {
            self.release_in_flight(id);
        }
    }

    pub(crate) fn poll_closed_shells(&mut self) -> bool {
        use crate::transport::Event;
        let before = self.held.len();
        self.held.retain(|id, held| {
            let Some(incoming) = &held.closing else {
                return true;
            };
            while let Ok(event) = incoming.try_recv() {
                if matches!(event, Event::PromptAcknowledged { attempted, .. } if attempted == *id)
                {
                    return false;
                }
            }
            !incoming.is_closed()
        });
        before != self.held.len()
    }

    pub(crate) fn has_for_state(&self, s: &State) -> bool {
        let Some(target) = super::recall::command_target(s) else {
            return false;
        };
        self.held.values().any(|held| held.attempt.target == target)
    }

    pub(crate) fn has_for_session(&self, session_id: &str) -> bool {
        self.held
            .values()
            .any(|held| held.attempt.target.1 == session_id)
    }
}

pub(super) fn slash_fingerprint(name: &str, args: &str) -> String {
    let mut bytes = Vec::with_capacity(name.len() + args.len() + 1);
    bytes.extend_from_slice(name.as_bytes());
    bytes.push(0);
    bytes.extend_from_slice(args.as_bytes());
    codenomad_client::speech::sha256_bytes_hex(&bytes)
}

pub(super) fn shell_fingerprint(command: &str) -> String {
    let mut bytes = Vec::with_capacity(command.len() + 1);
    bytes.push(0);
    bytes.extend_from_slice(command.as_bytes());
    codenomad_client::speech::sha256_bytes_hex(&bytes)
}

fn matches_held(s: &State, unconfirmed_only: bool) -> bool {
    let Some(target) = super::recall::command_target(s) else {
        return false;
    };
    let has_saved = s
        .workspace
        .as_ref()
        .is_some_and(|ui| ui.has_saved_command(s));
    let has_held = s
        .command_receipts
        .held
        .values()
        .any(|held| (!unconfirmed_only || held.unconfirmed) && held.attempt.target == target);
    if !has_saved && !has_held {
        return false;
    }
    if s.composer.shell_mode {
        let Some(command) = s.composer.draft.resolve_shell(&s.draft) else {
            return false;
        };
        if has_saved
            && s.workspace
                .as_ref()
                .is_some_and(|ui| ui.matches_saved_command(s, &shell_fingerprint(&command)))
        {
            return true;
        }
        return has_held
            && s.command_receipts.held.values().any(|held| {
                (!unconfirmed_only || held.unconfirmed)
                    && held.attempt.target == target
                    && matches!(&held.attempt.kind, CommandKind::Shell { command: cmd } if cmd == &command)
            });
    }
    let Some((name, args)) = super::picker::command_parts(&s.draft.text) else {
        return false;
    };
    let Some(args) = s.composer.draft.resolve_args(&s.draft, args) else {
        return false;
    };
    if has_saved
        && s.workspace
            .as_ref()
            .is_some_and(|ui| ui.matches_saved_command(s, &slash_fingerprint(name, &args)))
    {
        return true;
    }

    has_held
        && s.command_receipts.held.values().any(|held| {
            (!unconfirmed_only || held.unconfirmed)
                && held.attempt.target == target
                && matches!(
                    &held.attempt.kind,
                    CommandKind::Slash {
                        name: held_name,
                        args: held_args
                    } if held_name == name && held_args == &args
                )
        })
}

pub(super) fn repeats(s: &State) -> bool {
    matches_held(s, false)
}

pub(super) fn repeats_unconfirmed(s: &State) -> bool {
    matches_held(s, true)
}
