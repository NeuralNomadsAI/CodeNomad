//! `agent.updated` and provider/model updates coalesce into one refresh per burst:
//! `agent.updated` feeds `@` mentions and the conversation's agent selector, and
//! provider/model updates refresh the current directory's model catalog.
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
    models_changed: bool,
    models_due: Option<f64>,
}

impl AgentsRefresh {
    pub(crate) fn changed(&mut self) {
        self.changed = true;
    }

    pub(crate) fn models_changed(&mut self) {
        self.models_changed = true;
    }

    pub(crate) fn on_tab_stash(&mut self) {
        *self = Self::default();
    }
}

pub(crate) fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let mut trigger_models = false;
    {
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
        if refresh.models_changed {
            let due = *refresh.models_due.get_or_insert(now + SETTLE_SECONDS);
            if now < due {
                tx.wake_after(Duration::from_secs_f64(due - now));
            } else {
                refresh.models_changed = false;
                refresh.models_due = None;
                trigger_models = true;
            }
        }
    }
    let mut models_done = false;
    if trigger_models {
        if let Some(agent) = s.agent.as_mut() {
            agent.models_changed();
        } else if s.no_session_composer_active() {
            let wake = s.wake.clone();
            s.composer.pre_session.models_changed(wake);
        }
        models_done = true;
    }
    let mut agents_done = false;
    // An open `@` list reads the agents too: its reply serves the selector.
    if s.composer.agents_refresh.selector && !s.composer.picker.reading_mentions() {
        let handled = if let Some(agent) = s.agent.as_mut() {
            agent.agents_changed(s.composer.picker.listed_agents())
        } else {
            if s.no_session_composer_active() {
                let wake = s.wake.clone();
                s.composer.pre_session.agents_changed(wake);
            }
            true
        };
        if handled {
            s.composer.agents_refresh.selector = false;
            agents_done = true;
        }
    }
    agents_done || models_done
}
