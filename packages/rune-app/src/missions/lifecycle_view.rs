use super::{
    Gesture, Lifecycle, Panel, Source,
    directory::{StagedAction, StagedPrimaryKind},
};
use crate::{State, strings::t};
use codenomad_client::missions::{LifecycleAction, RunState, Status};
use rune::{El, Tx};
use rune_theme_codenomad::{
    document_reader::editor,
    layout,
    missions::{self as mtheme, CalloutTone},
};
use std::rc::Rc;

pub(crate) type Act = fn(&mut State, &Source, Gesture);

/// Stages the selected mission's lifecycle toolbar actions (Primary Play/Pause/Check,
/// Stop, and overflow Interrupt/Replay) onto `panel.toolbar_staging` for Barre 2 in the
/// panel header, and returns only live status/error callouts and unsettled control fields
/// for the expanded detail area.
pub(crate) fn controls(panel: &Panel, owner: &Lifecycle, occurrence: &str, act: Act) -> Option<El> {
    {
        let mut staging = panel.toolbar_staging.borrow_mut();
        staging.primary = None;
        staging.stop = None;
        staging.interrupt = None;
        staging.replay = None;
    }
    let Some((source, header)) = panel.control_source(occurrence) else {
        return None;
    };
    let revision = header.root.revision;
    let ready = panel.detail.header_authoritative();
    let form_open = panel.inline_form_open();
    let pausing = Lifecycle::allow(
        header,
        LifecycleAction::Pause,
        false,
        panel.paused_mission_working(),
    );
    let unresolved = owner.unresolved(&source, header);
    let busy = owner.busy(&source);
    {
        let mut staging = panel.toolbar_staging.borrow_mut();
        if unresolved || busy {
            let origin = source.clone();
            staging.primary = Some(StagedAction {
                glyph: &mtheme::REFRESH_CW,
                label: t("missionsPanel.action.checkStatus"),
                help: None,
                disabled: busy || form_open,
                focusable_when_disabled: true,
                primary_kind: Some(StagedPrimaryKind::Check),
                press: Rc::new(move |s: &mut State, tx: &mut Tx| {
                    act(s, &origin, Gesture::Check);
                    tx.instant();
                }),
            });
            if owner.replayable(&source, revision) {
                let origin = source.clone();
                staging.replay = Some(StagedAction {
                    glyph: &mtheme::REFRESH_CW,
                    label: t("missions.control.refreshResend"),
                    help: None,
                    disabled: !ready || form_open,
                    focusable_when_disabled: false,
                    primary_kind: None,
                    press: Rc::new(move |s: &mut State, tx: &mut Tx| {
                        act(s, &origin, Gesture::Replay);
                        tx.instant();
                    }),
                });
            }
        } else if header.root.status == Status::Active
            && header.root.run_state != Some(RunState::Stopped)
        {
            let disabled =
                !ready || !owner.idle(&source, header) || form_open || header.root.stop_pending;
            let (action, graceful, label, glyph, kind) = match header.root.run_state {
                Some(RunState::Prepared) => (
                    LifecycleAction::Start,
                    false,
                    "missionsPanel.action.start",
                    &mtheme::PLAY,
                    StagedPrimaryKind::Start,
                ),
                Some(RunState::Paused) => (
                    LifecycleAction::Start,
                    false,
                    "missionsPanel.action.resume",
                    &mtheme::PLAY,
                    StagedPrimaryKind::Resume,
                ),
                _ => (
                    LifecycleAction::Pause,
                    true,
                    "missionsPanel.action.pause",
                    &mtheme::PAUSE,
                    StagedPrimaryKind::Pause,
                ),
            };
            let origin = source.clone();
            staging.primary = Some(StagedAction {
                glyph,
                label: t(label),
                help: None,
                disabled,
                focusable_when_disabled: true,
                primary_kind: Some(kind),
                press: Rc::new(move |s: &mut State, tx: &mut Tx| {
                    act(s, &origin, Gesture::New(action, graceful, revision));
                    tx.instant();
                }),
            });
            if pausing {
                let origin = source.clone();
                staging.interrupt = Some(StagedAction {
                    glyph: &mtheme::PAUSE_CIRCLE,
                    label: t("missionsPanel.action.interruptNow"),
                    help: None,
                    disabled,
                    focusable_when_disabled: false,
                    primary_kind: None,
                    press: Rc::new(move |s: &mut State, tx: &mut Tx| {
                        act(
                            s,
                            &origin,
                            Gesture::New(LifecycleAction::Pause, false, revision),
                        );
                        tx.instant();
                    }),
                });
            }
        }
        if Lifecycle::allow(header, LifecycleAction::Stop, false, false)
            && (owner.can_stop(&source, header) || busy)
        {
            let disabled = !ready || !owner.can_stop(&source, header) || form_open;
            let origin = source.clone();
            staging.stop = Some(StagedAction {
                glyph: &mtheme::SQUARE,
                label: t("missions.control.run.stop"),
                help: None,
                disabled,
                focusable_when_disabled: false,
                primary_kind: None,
                press: Rc::new(move |s: &mut State, tx: &mut Tx| {
                    act(s, &origin, Gesture::StopDialog(revision));
                    tx.instant();
                }),
            });
        }
    }
    let unsettled_control = header.control.as_ref().filter(|control| {
        control.pending > 0 || control.unconfirmed_receipts > 0 || control.partial_descendants > 0
    });
    let partial_descendants =
        unsettled_control.is_some_and(|control| control.partial_descendants > 0);
    let has_extra = busy
        || unresolved
        || owner.feedback(&source).is_some()
        || pausing
        || unsettled_control.is_some();
    if !has_extra {
        return None;
    }
    let mut view = mtheme::column();
    if busy {
        view = view.child(mtheme::callout(
            t("missions.control.run.checking"),
            CalloutTone::Info,
            "status",
        ));
    } else if unresolved {
        view = view.child(mtheme::callout(
            t("missions.control.run.error"),
            CalloutTone::Danger,
            "alert",
        ));
    } else if let Some(key) = owner.feedback(&source) {
        view = view.child(mtheme::callout(t(key), CalloutTone::Danger, "alert"));
    } else if pausing {
        view = view.child(mtheme::callout(
            t("missions.control.run.pausing"),
            CalloutTone::Warning,
            "status",
        ));
    } else if partial_descendants {
        view = view.child(mtheme::callout(
            t("missions.control.run.partialInterrupt"),
            CalloutTone::Warning,
            "status",
        ));
    }
    if let Some(control) = unsettled_control {
        view = view.child(super::control_fields::view(
            &panel.control_fields,
            control,
            ready,
            &source,
            act,
        ));
    }
    Some(view)
}

pub(crate) fn confirmation(owner: &Lifecycle, act: Act) -> Option<El> {
    let (source, _) = owner.confirmation.clone()?;
    Some(editor::confirmation_danger(
        layout::dark(),
        t("missions.control.run.stopConfirm"),
        t("missions.control.cancel"),
        t("missions.control.run.stop"),
        move |s: &mut State, accept, tx: &mut Tx| {
            act(s, &source, Gesture::ConfirmStop(accept));
            tx.instant();
        },
    ))
}
