pub(super) const MAX_MISSION_NOTICES: usize = 128;

fn has_generic_mission_activity(
    batch: &[crate::transport::WorkspaceEvent],
    workspace_id: &str,
) -> bool {
    batch.iter().any(|item| {
        matches!(
            item,
            crate::transport::WorkspaceEvent::MissionActivityChanged {
                workspace_id: w,
                session_id: None,
                settled_request: None,
            } if w == workspace_id
        )
    })
}

/// Collapses unsettled `MissionActivityChanged` notices for `workspace_id` into at most one
/// workspace-wide notice without dropping `settled_request: Some(...)`.
/// Returns `true` when the workspace-wide notice is present in `batch` afterwards.
fn collapse_mission_activity(
    batch: &mut Vec<crate::transport::WorkspaceEvent>,
    workspace_id: &str,
    ensure_generic: bool,
) -> bool {
    use crate::transport::WorkspaceEvent::MissionActivityChanged;
    let before = batch.len();
    batch.retain(|item| {
        !matches!(
            item,
            MissionActivityChanged {
                workspace_id: w,
                settled_request: None,
                ..
            } if w == workspace_id
        )
    });
    let removed = batch.len() < before;
    if !(ensure_generic || removed) {
        return has_generic_mission_activity(batch, workspace_id);
    }
    if has_generic_mission_activity(batch, workspace_id) {
        return true;
    }
    if batch.len() < MAX_MISSION_NOTICES {
        batch.push(MissionActivityChanged {
            workspace_id: workspace_id.to_owned(),
            session_id: None,
            settled_request: None,
        });
        return true;
    }
    false
}

/// Coalesces Mission notices into `batch`. Returns `(changed, overflowed)` where `overflowed`
/// is only set when notices cannot fit within `MAX_MISSION_NOTICES` after collapsing unsettled
/// activity notices.
pub(super) fn push_mission_notice(
    batch: &mut Vec<crate::transport::WorkspaceEvent>,
    event: crate::transport::WorkspaceEvent,
) -> (bool, bool) {
    use crate::transport::WorkspaceEvent::{
        MissionActivityChanged, MissionChanged, MissionsReconnected, SessionGoalChanged,
    };
    match event {
        MissionChanged {
            workspace_id,
            mission_id,
            revision,
        } => {
            if let Some(MissionChanged { revision: prev, .. }) = batch.iter_mut().find(|item| {
                matches!(
                    item,
                    MissionChanged {
                        workspace_id: w,
                        mission_id: m,
                        ..
                    } if w == &workspace_id && m == &mission_id
                )
            }) {
                let next = (*prev).max(revision);
                let changed = next != *prev;
                *prev = next;
                return (changed, false);
            }
            if batch.len() >= MAX_MISSION_NOTICES {
                collapse_mission_activity(batch, &workspace_id, false);
            }
            if batch.len() >= MAX_MISSION_NOTICES {
                batch.clear();
                batch.push(MissionChanged {
                    workspace_id,
                    mission_id,
                    revision,
                });
                return (true, true);
            }
            batch.push(MissionChanged {
                workspace_id,
                mission_id,
                revision,
            });
            (true, false)
        }
        MissionActivityChanged {
            workspace_id,
            session_id,
            settled_request,
        } => {
            if settled_request.is_none() {
                if has_generic_mission_activity(batch, &workspace_id) {
                    return (false, false);
                }
                if session_id.is_none() {
                    batch.retain(|item| {
                        !matches!(
                            item,
                            MissionActivityChanged {
                                workspace_id: w,
                                settled_request: None,
                                ..
                            } if w == &workspace_id
                        )
                    });
                } else if batch.iter().any(|item| {
                    matches!(
                        item,
                        MissionActivityChanged {
                            workspace_id: w,
                            session_id: s,
                            ..
                        } if w == &workspace_id && s == &session_id
                    )
                }) {
                    return (false, false);
                }
            } else if batch.iter().any(|item| {
                matches!(
                    item,
                    MissionActivityChanged {
                        workspace_id: w,
                        session_id: s,
                        settled_request: r,
                    } if w == &workspace_id && s == &session_id && r == &settled_request
                )
            }) {
                return (false, false);
            }
            if batch.len() >= MAX_MISSION_NOTICES {
                let collapsed =
                    collapse_mission_activity(batch, &workspace_id, settled_request.is_none());
                if settled_request.is_none() {
                    if collapsed {
                        return (true, false);
                    }
                    batch.clear();
                    batch.push(MissionActivityChanged {
                        workspace_id,
                        session_id: None,
                        settled_request: None,
                    });
                    return (true, true);
                }
                if batch.len() >= MAX_MISSION_NOTICES {
                    batch.clear();
                    batch.push(MissionActivityChanged {
                        workspace_id,
                        session_id,
                        settled_request,
                    });
                    return (true, true);
                }
            }
            batch.push(MissionActivityChanged {
                workspace_id,
                session_id,
                settled_request,
            });
            (true, false)
        }
        SessionGoalChanged {
            workspace_id,
            session_id,
            snapshot,
        } => {
            if let Some(SessionGoalChanged { snapshot: prev, .. }) = batch.iter_mut().find(|item| {
                matches!(
                    item,
                    SessionGoalChanged {
                        workspace_id: w,
                        session_id: s,
                        ..
                    } if w == &workspace_id && s == &session_id
                )
            }) {
                let changed = *prev != snapshot;
                *prev = snapshot;
                return (changed, false);
            }
            if batch.len() >= MAX_MISSION_NOTICES {
                collapse_mission_activity(batch, &workspace_id, false);
            }
            if batch.len() >= MAX_MISSION_NOTICES {
                batch.clear();
                batch.push(SessionGoalChanged {
                    workspace_id,
                    session_id,
                    snapshot,
                });
                return (true, true);
            }
            batch.push(SessionGoalChanged {
                workspace_id,
                session_id,
                snapshot,
            });
            (true, false)
        }
        MissionsReconnected { workspace_id } => {
            if batch
                .iter()
                .any(|item| matches!(item, MissionsReconnected { workspace_id: w } if w == &workspace_id))
            {
                return (false, false);
            }
            if batch.len() >= MAX_MISSION_NOTICES {
                batch.clear();
                batch.push(MissionsReconnected { workspace_id });
                return (true, true);
            }
            batch.push(MissionsReconnected { workspace_id });
            (true, false)
        }
        other => {
            let overflow = if batch.len() >= MAX_MISSION_NOTICES {
                batch.clear();
                true
            } else {
                false
            };
            batch.push(other);
            (true, overflow)
        }
    }
}
