use super::menu::RowLabels;
use crate::{
    Phase, State,
    workspace::{self, SessionRowStatus},
};
use rune_theme_codenomad::{catalogue, shell::notices::sidebar::SessionBadgeKind};

pub(in crate::shell) fn format_retrying_in(render_locale: &str, seconds: u64) -> String {
    if seconds < 60 {
        return catalogue::format(
            render_locale,
            "sessionList.status.retryingIn",
            &[("seconds", &seconds.to_string())],
        );
    }
    catalogue::format(
        render_locale,
        "sessionList.status.retryingInDuration",
        &[("duration", &retry_duration(seconds))],
    )
}

pub(in crate::shell) fn retry_duration(seconds: u64) -> String {
    if seconds < 60 {
        return format!("{seconds}s");
    }
    let hours = seconds / 3_600;
    let minutes = (seconds % 3_600) / 60;
    if hours > 0 && minutes > 0 {
        format!("{hours}h {minutes}m")
    } else if hours > 0 {
        format!("{hours}h")
    } else {
        format!("{minutes}m")
    }
}

fn format_retrying_badge(
    render_locale: &str,
    labels: &RowLabels,
    seconds: u64,
    attempt: u32,
    message: &str,
) -> (std::borrow::Cow<'static, str>, Option<String>) {
    let label = if seconds > 0 {
        std::borrow::Cow::Owned(format_retrying_in(render_locale, seconds))
    } else {
        std::borrow::Cow::Borrowed(labels.status_retrying)
    };
    let tooltip = (!message.is_empty() || attempt > 0).then(|| {
        catalogue::format(
            render_locale,
            "sessionList.status.retryTooltip",
            &[("message", message), ("attempt", &attempt.to_string())],
        )
    });
    (label, tooltip)
}

pub(super) fn row_has_badge(s: &State, id: &str) -> bool {
    if workspace::session_badge_state(s, id).is_some() {
        return true;
    }
    let active_chat = workspace::active_session(s) == Some(id) && !s.screen.is_launcher();
    active_chat
        && (s.phase == Phase::Streaming
            || s.phase.reconnecting()
            || s.agent.as_ref().is_some_and(|a| {
                a.has_own_permissions() || a.has_own_forms() || (a.online && a.running)
            }))
}

pub(super) fn row_badge_info(
    s: &State,
    id: &str,
    selected: bool,
    render_locale: &str,
    labels: &RowLabels,
) -> Option<(
    SessionBadgeKind,
    std::borrow::Cow<'static, str>,
    Option<String>,
    bool,
)> {
    let active_chat = selected && !s.screen.is_launcher();
    let row_status = workspace::session_badge_state(s, id);
    if matches!(row_status, Some(SessionRowStatus::NeedsPermission))
        || (active_chat && s.agent.as_ref().is_some_and(|a| a.has_own_permissions()))
    {
        return Some((
            SessionBadgeKind::Permission,
            std::borrow::Cow::Borrowed(labels.status_needs_permission),
            None,
            false,
        ));
    }
    if matches!(row_status, Some(SessionRowStatus::NeedsInput))
        || (active_chat && s.agent.as_ref().is_some_and(|a| a.has_own_forms()))
    {
        return Some((
            SessionBadgeKind::Permission,
            std::borrow::Cow::Borrowed(labels.status_needs_input),
            None,
            false,
        ));
    }
    if let Some(SessionRowStatus::Retrying {
        seconds,
        attempt,
        ref details,
    }) = row_status
    {
        let (label, tooltip) =
            format_retrying_badge(render_locale, labels, seconds, attempt, &details.message);
        return Some((SessionBadgeKind::Retrying, label, tooltip, false));
    }
    if active_chat && s.phase.reconnecting() {
        return Some((
            SessionBadgeKind::Retrying,
            std::borrow::Cow::Borrowed(labels.status_reconnecting),
            None,
            false,
        ));
    }
    if matches!(row_status, Some(SessionRowStatus::Compacting)) {
        return Some((
            SessionBadgeKind::Compacting,
            std::borrow::Cow::Borrowed(labels.status_compacting),
            None,
            false,
        ));
    }
    if active_chat
        && (s.phase == Phase::Streaming || s.agent.as_ref().is_some_and(|a| a.online && a.running))
    {
        return Some((
            SessionBadgeKind::Working,
            std::borrow::Cow::Borrowed(labels.status_working),
            None,
            false,
        ));
    }
    match row_status {
        Some(SessionRowStatus::Working) => Some((
            SessionBadgeKind::Working,
            std::borrow::Cow::Borrowed(labels.status_working),
            None,
            false,
        )),
        Some(SessionRowStatus::Interrupted) => Some((
            SessionBadgeKind::Interrupted,
            std::borrow::Cow::Borrowed(labels.status_interrupted),
            None,
            true,
        )),
        Some(SessionRowStatus::Idle) => Some((
            SessionBadgeKind::Idle,
            std::borrow::Cow::Borrowed(labels.status_idle),
            None,
            true,
        )),
        Some(
            SessionRowStatus::NeedsPermission
            | SessionRowStatus::NeedsInput
            | SessionRowStatus::Retrying { .. }
            | SessionRowStatus::Compacting,
        )
        | None => None,
    }
}

#[derive(Default)]
pub(super) struct DescendantActivity {
    permission: usize,
    working: usize,
    compacting: usize,
    interrupted: usize,
    idle: usize,
}

impl DescendantActivity {
    pub(super) fn highest_kind(&self) -> Option<SessionBadgeKind> {
        if self.permission > 0 {
            Some(SessionBadgeKind::Permission)
        } else if self.working > 0 {
            Some(SessionBadgeKind::Working)
        } else if self.compacting > 0 {
            Some(SessionBadgeKind::Compacting)
        } else if self.interrupted > 0 {
            Some(SessionBadgeKind::Interrupted)
        } else if self.idle > 0 {
            Some(SessionBadgeKind::Idle)
        } else {
            None
        }
    }

    pub(super) fn summary(&self, render_locale: &str) -> Option<String> {
        let mut parts = Vec::new();
        let mut push_part = |count: usize, one: &str, other: &str| {
            if count > 0 {
                let key = if count == 1 { one } else { other };
                parts.push(catalogue::format(
                    render_locale,
                    key,
                    &[("count", &count.to_string())],
                ));
            }
        };
        push_part(
            self.permission,
            "sessionList.childActivity.permission.one",
            "sessionList.childActivity.permission.other",
        );
        push_part(
            self.working,
            "sessionList.childActivity.working.one",
            "sessionList.childActivity.working.other",
        );
        push_part(
            self.compacting,
            "sessionList.childActivity.compacting.one",
            "sessionList.childActivity.compacting.other",
        );
        push_part(
            self.interrupted,
            "sessionList.childActivity.interrupted.one",
            "sessionList.childActivity.interrupted.other",
        );
        push_part(
            self.idle,
            "sessionList.childActivity.idle.one",
            "sessionList.childActivity.idle.other",
        );
        (!parts.is_empty()).then(|| parts.join(", "))
    }
}

pub(super) fn descendant_activity(
    s: &State,
    parent_archived: bool,
    descendants: &[(String, bool)],
) -> DescendantActivity {
    let active = workspace::active_session(s);
    let mut activity = DescendantActivity::default();
    for (id, descendant_archived) in descendants {
        let archived = parent_archived || *descendant_archived;
        let active_working = active == Some(id.as_str())
            && (s.phase == Phase::Streaming
                || s.phase.reconnecting()
                || s.agent.as_ref().is_some_and(|a| a.online && a.running));
        match workspace::session_badge_state(s, id) {
            Some(SessionRowStatus::NeedsPermission | SessionRowStatus::NeedsInput) => {
                activity.permission += 1;
            }
            Some(SessionRowStatus::Working | SessionRowStatus::Retrying { .. }) => {
                activity.working += 1;
            }
            Some(SessionRowStatus::Compacting) => activity.compacting += 1,
            _ if active_working => activity.working += 1,
            Some(SessionRowStatus::Interrupted) if !archived => activity.interrupted += 1,
            Some(SessionRowStatus::Idle) if !archived => activity.idle += 1,
            Some(SessionRowStatus::Idle | SessionRowStatus::Interrupted) | None => {}
        }
    }
    activity
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descendant_activity_tracks_interrupted_children_and_respects_archive() {
        let mut s = crate::init();
        crate::gallery::shell::fixture(&mut s);
        let project = crate::catalog::Project {
            id: "ws-desc".into(),
            path: "/repo".into(),
            temporary: false,
        };
        let mut ui = workspace::Ui::new();
        ui.fixture_ready();
        s.workspace = Some(ui);
        if let Some(l) = s.screen.launcher_mut() {
            l.project = Some(project.clone());
        }
        workspace::opened(&mut s, &project);
        workspace::fixture_session_marker(
            &mut s,
            "child-int",
            Some("root"),
            SessionRowStatus::Interrupted,
        );
        workspace::fixture_session_marker(
            &mut s,
            "child-idle",
            Some("root"),
            SessionRowStatus::Idle,
        );

        let activity = descendant_activity(
            &s,
            false,
            &[("child-int".into(), false), ("child-idle".into(), false)],
        );
        assert_eq!(activity.highest_kind(), Some(SessionBadgeKind::Interrupted));
        assert_eq!(
            activity.summary("en").as_deref(),
            Some("1 subsession interrupted, 1 subsession idle")
        );

        let archived_activity = descendant_activity(&s, false, &[("child-int".into(), true)]);
        assert_eq!(archived_activity.highest_kind(), None);
        assert_eq!(archived_activity.summary("en"), None);
    }
}
