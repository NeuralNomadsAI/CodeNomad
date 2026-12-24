//! `agent.updated` reaches the `@` mentions and the conversation's agent selector: one refresh
//! for a burst, and one read of the list when both show it.
use crate::State;
use rune::Tx;
use std::time::Duration;

/// An extension writes its files one by one, with an event each.
const SETTLE_SECONDS: f64 = 0.3;

#[derive(Default)]
pub(crate) struct AgentsRefresh {
    changed: bool,
    due: Option<f64>,
    /// The selector's list is still to replace.
    selector: bool,
}

impl AgentsRefresh {
    pub(crate) fn changed(&mut self) {
        self.changed = true;
    }
}

pub(crate) fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let refresh = &mut s.composer.agents_refresh;
    if refresh.changed {
        let due = *refresh.due.get_or_insert(now + SETTLE_SECONDS);
        if now < due {
            tx.wake_after(Duration::from_secs_f64(due - now));
        } else {
            refresh.changed = false;
            refresh.due = None;
            refresh.selector = true;
            s.composer.picker.mentions_changed(&s.reads, &s.wake);
        }
    }
    // An open `@` list reads the agents too: its reply serves the selector.
    if !s.composer.agents_refresh.selector || s.composer.picker.reading_mentions() {
        return false;
    }
    if let Some(agent) = s.agent.as_mut()
        && !agent.agents_changed(s.composer.picker.listed_agents())
    {
        return false;
    }
    s.composer.agents_refresh.selector = false;
    true
}
