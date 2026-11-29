//! On-demand briefing controls and coordinator conversation navigation.
//! Mirrors `packages/ui/src/components/mission-briefing.tsx` and
//! `packages/ui/src/components/mission-selected-actions.tsx`.
use super::{
    Panel,
    briefing::{BriefingGesture, BriefingKey, BriefingPhase, BriefingRequests},
    directory::StagedAction,
};
use crate::{State, strings::t};
use rune::{El, Tx};
use rune_theme_codenomad::{
    document_reader::editor,
    git_panel::{self as theme, ButtonLook::Flat},
    layout,
    missions::{self as mtheme, CalloutTone},
};
use std::rc::Rc;

pub(crate) type BriefingAct = fn(&mut State, &str, &BriefingKey, BriefingGesture);
pub(crate) type OpenConversation = fn(&mut State, String, &mut Tx);

/// Stages the selected mission's on-demand "Request an update" action onto
/// `panel.toolbar_staging` (consumed by the `…` overflow menu in Barre 2) and
/// returns only briefing feedback callouts and recovery follow-up actions.
pub(crate) fn controls(
    panel: &Panel,
    owner: &BriefingRequests,
    occurrence: &str,
    act: BriefingAct,
    open: OpenConversation,
) -> El {
    panel.toolbar_staging.borrow_mut().request_update = None;
    let Some((key, header)) = panel.briefing_source() else {
        return rune::el();
    };
    let available = header.accepts_coordinator_message();
    let phase = owner.visible_phase(&key, header);
    let waiting = owner.waiting(&key, header);
    let messaging_disabled = panel.detail.failed;
    let request_disabled = waiting || messaging_disabled || owner.at_capacity(&key);
    if available {
        let label = if !waiting {
            t("missionsPanel.action.requestUpdate")
        } else if phase == Some(&BriefingPhase::Uncertain) {
            t("missionsPanel.action.requestUpdateUncertain")
        } else {
            t("missionsPanel.action.requestUpdatePending")
        };
        let help = waiting
            .then(|| phase.and_then(BriefingPhase::message_key).map(t))
            .flatten();
        let origin_occ = occurrence.to_owned();
        let origin_key = key.clone();
        panel.toolbar_staging.borrow_mut().request_update = Some(StagedAction {
            glyph: &mtheme::REFRESH_CW,
            label,
            help,
            disabled: request_disabled,
            focusable_when_disabled: true,
            primary_kind: None,
            press: Rc::new(move |s: &mut State, tx: &mut Tx| {
                act(s, &origin_occ, &origin_key, BriefingGesture::Ask);
                tx.instant();
            }),
        });
    }
    feedback_body::<State>(
        &key,
        header,
        owner,
        messaging_disabled,
        occurrence,
        act,
        open,
    )
}

fn feedback_body<S: 'static>(
    key: &BriefingKey,
    header: &codenomad_client::missions::MapHeader,
    owner: &BriefingRequests,
    messaging_disabled: bool,
    occurrence: &str,
    act: fn(&mut S, &str, &BriefingKey, BriefingGesture),
    open: fn(&mut S, String, &mut Tx),
) -> El {
    let available = header.accepts_coordinator_message();
    let phase = owner.visible_phase(key, header);
    let Some(phase) = phase else {
        return rune::el();
    };
    let Some(msg_key) = phase.message_key() else {
        return rune::el();
    };
    let coordinator = header.root.coordinator_session_id().to_owned();
    let role = if phase.is_alert() { "alert" } else { "status" };
    let tone = if phase.is_alert() {
        CalloutTone::Danger
    } else {
        CalloutTone::Info
    };
    let mut view = mtheme::column()
        .child(mtheme::callout(t(msg_key), tone, role).key("mission-briefing-feedback"));
    if phase.offers_followup() {
        let coord_followup = coordinator;
        let origin_occ = occurrence.to_owned();
        let origin_key = key.clone();
        let followup_new_disabled = !available || messaging_disabled;
        let followup = layout::action_row()
            .child(
                theme::button(
                    t("missions.control.openCoordinator"),
                    Flat,
                    false,
                    move |s: &mut S, tx| {
                        if !messaging_disabled {
                            open(s, coord_followup.clone(), tx);
                            tx.instant();
                        }
                    },
                )
                .disabled(messaging_disabled)
                .focusable(true)
                .key("mission-briefing-open-coordinator"),
            )
            .child(
                theme::button(
                    t("missions.briefing.newRequest"),
                    Flat,
                    false,
                    move |s: &mut S, tx| {
                        if !followup_new_disabled {
                            act(
                                s,
                                &origin_occ,
                                &origin_key,
                                BriefingGesture::ConfirmNewDialog,
                            );
                            tx.instant();
                        }
                    },
                )
                .disabled(followup_new_disabled)
                .focusable(true)
                .key("mission-briefing-new-request"),
            );
        view = view.child(followup);
    }
    view
}

pub(crate) fn confirmation(owner: &BriefingRequests, act: BriefingAct) -> Option<El> {
    let (occurrence, key) = owner.confirmation.clone()?;
    Some(editor::confirmation(
        layout::dark(),
        t("missions.briefing.newConfirm"),
        t("missions.control.cancel"),
        t("missions.briefing.newRequest"),
        move |s: &mut State, accept, tx: &mut Tx| {
            act(s, &occurrence, &key, BriefingGesture::ConfirmNew(accept));
            tx.instant();
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use codenomad_client::missions::MapHeader;
    use rune::{Env, Runtime};
    use serde_json::json;

    fn sample_header() -> MapHeader {
        serde_json::from_value(json!({
            "root": {
                "id": "msn-1", "title": "Mission", "excerpt": "Obj",
                "status": "active", "runState": "running", "revision": 5,
                "projectID": "proj-1", "projectCanonical": "/repo",
                "coordinatorSessionId": "ses_coord", "version": 1,
                "template": "custom", "createdAt": 1.0, "updatedAt": 2.0,
                "historyTruncated": false, "bodies": {}
            },
            "tasks": {
                "page": {"order": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "offset": 0, "end": 0, "total": 0, "counts": {}, "reports": 0},
                "pins": [], "reportPins": [], "version": "1"
            },
            "collections": {
                "actors": {"characters": 2, "digest": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "total": 0, "array": true},
                "history": {"characters": 2, "digest": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "total": 0, "array": true},
                "reports": {"characters": 2, "digest": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "total": 0, "array": true}
            }
        }))
        .unwrap()
    }

    #[test]
    fn uncertain_briefing_renders_alert_and_followup_actions() {
        let header = sample_header();
        let key = BriefingKey::fixture(&header);
        let mut owner = BriefingRequests::default();
        owner.fixture_phase(&key, "req-1", BriefingPhase::Uncertain);

        struct Fixture {
            key: BriefingKey,
            header: MapHeader,
            owner: BriefingRequests,
            confirm_dialogs: usize,
            opened: Vec<String>,
        }
        let mut rt = Runtime::new(
            Fixture {
                key,
                header,
                owner,
                confirm_dialogs: 0,
                opened: vec![],
            },
            |fixture, _| {
                crate::strings::with_locale("en", || {
                    feedback_body(
                        &fixture.key,
                        &fixture.header,
                        &fixture.owner,
                        false,
                        "tab-0",
                        |s: &mut Fixture, _, _, gesture| {
                            if matches!(gesture, BriefingGesture::ConfirmNewDialog) {
                                s.confirm_dialogs += 1;
                            }
                        },
                        |s: &mut Fixture, id, _| s.opened.push(id),
                    )
                })
            },
            (480.0, 480.0),
            Env::new(false, 1.0),
        );
        rt.frame(1.0 / 60.0);

        let by_key = |rt: &Runtime<Fixture>, key: &str| {
            rt.elements()
                .iter()
                .find(|el| el.key.as_deref() == Some(key))
                .cloned()
        };
        let feedback = by_key(&rt, "mission-briefing-feedback").expect("feedback note");
        assert_eq!(feedback.role, "alert");
        assert!(by_key(&rt, "mission-briefing-open-coordinator").is_some());
        assert!(by_key(&rt, "mission-briefing-new-request").is_some());

        // Clicking followup controls triggers coordinator open and new-request confirmation.
        let (x, y) = rt.find("mission-briefing-open-coordinator").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.opened, vec!["ses_coord"]);

        let (x, y) = rt.find("mission-briefing-new-request").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.confirm_dialogs, 1);
    }
}
