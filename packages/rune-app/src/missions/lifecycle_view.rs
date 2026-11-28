use super::{Gesture, Lifecycle, Panel, Source};
use crate::{State, strings::t};
use codenomad_client::missions::{LifecycleAction, RunState, Status};
use rune::{El, Tx};
use rune_theme_codenomad::{
    document_reader::editor,
    layout,
    missions::{self as mtheme, ActionTone, CalloutTone, Glyph},
};

pub(crate) type Act = fn(&mut State, &Source, Gesture);

pub(crate) fn controls(panel: &Panel, owner: &Lifecycle, occurrence: &str, act: Act) -> El {
    let Some((source, header)) = panel.control_source(occurrence) else {
        return rune::el();
    };
    let revision = header.root.revision;
    let ready = panel.detail.authoritative();
    let pausing = Lifecycle::allow(
        header,
        LifecycleAction::Pause,
        false,
        panel.observation.working(),
    );
    let mut row = mtheme::action_bar();
    let button = |glyph: &'static Glyph,
                  label: &str,
                  tone: ActionTone,
                  disabled: bool,
                  gesture: fn() -> Gesture,
                  key: &str| {
        let origin = source.clone();
        mtheme::toolbar_icon_button(
            glyph,
            label,
            tone,
            disabled,
            true,
            None,
            move |s: &mut State, tx| {
                act(s, &origin, gesture());
                tx.instant();
            },
        )
        .key(key)
    };
    if owner.unresolved(&source, header) || owner.busy(&source) {
        row = row.child(button(
            &mtheme::REFRESH_CW,
            t("missionsPanel.action.checkStatus"),
            ActionTone::Neutral,
            owner.busy(&source),
            || Gesture::Check,
            "mission-control-primary",
        ));
        if owner.replayable(&source, revision) {
            row = row.child(button(
                &mtheme::REFRESH_CW,
                t("missions.control.refreshResend"),
                ActionTone::Neutral,
                !ready,
                || Gesture::Replay,
                "mission-control-replay",
            ));
        }
    } else if header.root.status == Status::Active
        && header.root.run_state != Some(RunState::Stopped)
    {
        let disabled = !ready || !owner.idle(&source, header);
        let (action, graceful, label, glyph, tone) = match header.root.run_state {
            Some(RunState::Prepared) => (
                LifecycleAction::Start,
                false,
                "missionsPanel.action.start",
                &mtheme::PLAY,
                ActionTone::Primary,
            ),
            Some(RunState::Paused) => (
                LifecycleAction::Start,
                false,
                "missionsPanel.action.resume",
                &mtheme::PLAY,
                ActionTone::Primary,
            ),
            _ => (
                LifecycleAction::Pause,
                true,
                "missionsPanel.action.pause",
                &mtheme::PAUSE,
                ActionTone::Neutral,
            ),
        };
        let origin = source.clone();
        row = row.child(
            mtheme::toolbar_icon_button(
                glyph,
                t(label),
                tone,
                disabled,
                true,
                None,
                move |s, tx| {
                    act(s, &origin, Gesture::New(action, graceful, revision));
                    tx.instant();
                },
            )
            .key("mission-control-primary"),
        );
        if pausing {
            let origin = source.clone();
            row = row.child(
                mtheme::toolbar_icon_button(
                    &mtheme::PAUSE_CIRCLE,
                    t("missionsPanel.action.interruptNow"),
                    ActionTone::Danger,
                    disabled,
                    false,
                    None,
                    move |s, tx| {
                        act(
                            s,
                            &origin,
                            Gesture::New(LifecycleAction::Pause, false, revision),
                        );
                        tx.instant();
                    },
                )
                .key("mission-control-interrupt"),
            );
        }
    }
    if Lifecycle::allow(header, LifecycleAction::Stop, false, false)
        && (owner.can_stop(&source, header) || owner.busy(&source))
    {
        let disabled = !ready || !owner.can_stop(&source, header);
        let origin = source.clone();
        row = row.child(
            mtheme::toolbar_icon_button(
                &mtheme::SQUARE,
                t("missions.control.run.stop"),
                ActionTone::Danger,
                disabled,
                false,
                None,
                move |s, tx| {
                    act(s, &origin, Gesture::StopDialog(revision));
                    tx.instant();
                },
            )
            .key("mission-control-stop"),
        );
    }
    let unsettled_control = header.control.as_ref().filter(|control| {
        control.pending > 0 || control.unconfirmed_receipts > 0 || control.partial_descendants > 0
    });
    let partial_descendants =
        unsettled_control.is_some_and(|control| control.partial_descendants > 0);
    let has_extra = owner.busy(&source)
        || owner.unresolved(&source, header)
        || owner.feedback(&source).is_some()
        || pausing
        || unsettled_control.is_some();
    if !has_extra {
        return row;
    }
    let mut view = mtheme::column().child(row);
    if owner.busy(&source) {
        view = view.child(mtheme::callout(
            t("missions.control.run.checking"),
            CalloutTone::Info,
            "status",
        ));
    } else if owner.unresolved(&source, header) {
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
    view
}

pub(crate) fn confirmation(owner: &Lifecycle, act: Act) -> Option<El> {
    let (source, _) = owner.confirmation.clone()?;
    Some(editor::confirmation(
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
