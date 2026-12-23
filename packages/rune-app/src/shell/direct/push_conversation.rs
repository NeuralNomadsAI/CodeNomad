//! Takes the tap on a "Needs input" or "Session done" alert to its conversation: the tab of its
//! project folder, opened when no tab has it.
use crate::State;
use rune::Tx;

pub(super) struct Goal {
    directory: String,
    session: String,
    /// Going anywhere else since the last step gives the goal up.
    ticket: u64,
    folder_asked: bool,
}

pub(super) fn start(s: &mut State, directory: String, session: String) {
    let ticket = s.notifications.supersede_navigation();
    s.shell.direct.push_conversation = Some(Goal {
        directory,
        session,
        ticket,
        folder_asked: false,
    });
    (s.wake)();
}

/// One step per poll, once the launcher is free. Returns whether it acted.
pub(super) fn follow(s: &mut State, tx: &mut Tx) -> bool {
    let Some(mut goal) = s.shell.direct.push_conversation.take() else {
        return false;
    };
    if goal.ticket != s.notifications.navigation_ticket() {
        return false;
    }
    let Some(launcher) = s
        .screen
        .launcher()
        .filter(|l| !l.pending && l.connection.is_some() && crate::workspace::input_ready(s))
    else {
        s.shell.direct.push_conversation = Some(goal);
        return false;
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
    } else if bound && crate::workspace::can_change_session(s) {
        crate::launcher::choose_destination(s, goal.session, Some(goal.ticket), tx);
        return true;
    } else if tab.is_none() && !bound && !goal.folder_asked {
        goal.folder_asked = true;
        crate::launcher::choose_project(s, &goal.directory, tx);
    } else {
        s.shell.direct.push_conversation = Some(goal);
        return false;
    }
    goal.ticket = s.notifications.navigation_ticket();
    s.shell.direct.push_conversation = Some(goal);
    true
}
