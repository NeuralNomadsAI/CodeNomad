//! Takes the tap on a "Needs input" or "Session done" alert, or a thread's link to a page on the
//! server's computer, to its conversation: the tab of its project folder, opened when no tab has it.
use crate::State;
use codenomad_client::runtime::Instant;
use rune::Tx;
use std::time::Duration;

/// How long after the tap the app may still move by itself.
const WAIT: Duration = Duration::from_secs(30);

pub(super) struct Goal {
    pub(super) directory: String,
    pub(super) session: String,
    /// The page to open in the conversation's preview.
    pub(super) link: Option<String>,
    /// Going anywhere else since the last step gives the goal up.
    ticket: u64,
    folder_asked: bool,
    pub(super) until: Instant,
}

pub(super) fn start(s: &mut State, directory: String, session: String, link: Option<String>) {
    let tapped = s.shell.direct.push_tapped.take();
    let ticket = s.notifications.supersede_navigation();
    s.shell.direct.push_conversation = Some(Goal {
        directory,
        session,
        link,
        ticket,
        folder_asked: false,
        until: tapped.unwrap_or_else(Instant::now) + WAIT,
    });
    (s.wake)();
}

/// One step per poll, until `until`. While the app is not ready the goal waits; a refused step
/// gives it up and shows the notification history instead. Returns whether it acted.
pub(super) fn follow(s: &mut State, tx: &mut Tx) -> bool {
    let Some(mut goal) = s.shell.direct.push_conversation.take() else {
        return false;
    };
    if Instant::now() >= goal.until || goal.ticket != s.notifications.navigation_ticket() {
        return false;
    }
    if crate::workspace::busy(s) {
        return wait(s, goal);
    }
    // No connection yet, or a server that has not said who it is: a restore waits for that too,
    // and tabs cannot be found without it.
    let Some(launcher) = s.screen.launcher().filter(|l| {
        l.connection.as_ref().is_some_and(|backend| {
            l.server_id.is_some() || !backend.client.needs_capability_recheck()
        })
    }) else {
        return wait(s, goal);
    };
    let bound = launcher
        .project
        .as_ref()
        .is_some_and(|p| codenomad_client::same_server_path(&p.path, &goal.directory));
    let tab = crate::workspace::open_tab_for_folder(s, &goal.directory);
    let elsewhere = tab.as_deref().filter(|tab| {
        s.workspace
            .as_ref()
            .is_some_and(|ui| ui.active_key() != *tab)
    });
    if let Some(tab) = elsewhere {
        crate::workspace::select(s, tab, tx);
        if s.workspace.as_ref().is_none_or(|ui| ui.active_key() != tab) {
            return give_up(s, tx);
        }
    } else if bound {
        if goal.link.is_some()
            && crate::preview::active_session_id(s).as_ref() == Some(&goal.session)
        {
            let tab = crate::preview::active_tab_key(s);
            let link = goal.link.as_deref();
            crate::preview::open_session_preview(s, &goal.session, &tab, link, None, tx);
            return true;
        }
        if !crate::workspace::can_change_session(s) {
            return wait(s, goal);
        }
        crate::launcher::choose_destination(s, goal.session.clone(), Some(goal.ticket), tx);
        if goal.link.is_none() {
            return true;
        }
    } else if tab.is_some() {
        // The tab's project is not restored yet.
        return wait(s, goal);
    } else if !goal.folder_asked {
        goal.folder_asked = true;
        crate::launcher::choose_project(s, &goal.directory, tx);
        // Refused: the tab limit, or no way to start the opening.
        if !s.screen.launcher().is_some_and(|l| l.pending) {
            return give_up(s, tx);
        }
    } else {
        // The opening finished without a tab.
        return give_up(s, tx);
    }
    goal.ticket = s.notifications.navigation_ticket();
    s.shell.direct.push_conversation = Some(goal);
    true
}

fn wait(s: &mut State, goal: Goal) -> bool {
    s.shell.direct.push_conversation = Some(goal);
    false
}

fn give_up(s: &mut State, tx: &mut Tx) -> bool {
    crate::shell::notifications::open_history(s, tx);
    true
}
