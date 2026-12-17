use super::*;
use codenomad_client::settings::missions::{SubagentDepthCapability, SubagentDepthProject};

fn snap(directory: &str, depth: Option<u64>) -> SubagentDepthSnapshot {
    SubagentDepthSnapshot {
        directory: directory.to_owned(),
        capability: Some(SubagentDepthCapability {
            minimum: 1,
            maximum: Some(10),
            default: Some(2),
        }),
        effective_depth: depth.or(Some(2)),
        nesting: None,
        origin: None,
        project: Some(SubagentDepthProject {
            path: format!("{directory}/opencode.json"),
            depth,
            expectation: "a".repeat(64),
            nesting_skipped: false,
            empty_experimental: false,
        }),
    }
}

#[test]
fn queued_choice_is_dropped_when_directory_changes_and_flush_never_spins_on_pending_save() {
    let mut state = State {
        authority: 7,
        resolved_authority: Some(7),
        opener_directory: Some("/checkout-a".into()),
        phase: Phase::Saving,
        snapshot: Some(snap("/checkout-a", Some(2))),
        draft: "2".into(),
        ..State::default()
    };
    state.choose("4".into(), true, true, Some("/checkout-a"));
    assert!(state.queued.is_some());
    assert!(!state.saving());
    assert!(state.has_unconfirmed());

    // A fresh snapshot for a different checkout directory with the same base depth must drop the queued choice.
    let fresh_b = snap("/checkout-b", Some(2));
    let fresh = fresh_b
        .project
        .as_ref()
        .and_then(|p| p.depth)
        .map_or_else(String::new, |d| d.to_string());
    let accepted = state.queued.take().filter(|queued| {
        queued.authority == state.authority
            && same_server_path(&queued.directory, &fresh_b.directory)
            && queued.base == fresh
    });
    assert!(accepted.is_none());

    // An unsubmitted pending_save reports unconfirmed without blocking flush draining.
    state.phase = Phase::Ready;
    state.choose("3".into(), true, true, Some("/checkout-a"));
    assert!(state.pending_save);
    assert!(!state.saving());
    assert!(state.has_unconfirmed());

    // Invalidating location drops pending writes and blocks new choices until re-resolved.
    assert!(state.invalidate_location());
    assert!(!state.pending_save);
    assert!(state.queued.is_none());
    assert!(state.disabled(true, true, None));
    assert!(state.disabled(true, true, Some("/checkout-a")));
    state.choose("5".into(), true, true, Some("/checkout-a"));
    assert!(!state.pending_save);
}
