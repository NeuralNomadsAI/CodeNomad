use super::super::{SECTION_MCP, SECTION_PLUGINS, SECTION_TOKENS, current, popover_view, reset};
use crate::{strings::t, workspace::RightPanelTab};
use rune_theme_codenomad::layout::Layout;

#[test]
fn customization_sweeps_across_status_sections_without_hiding_the_last_one() {
    reset();
    let mut state = crate::init();
    state.status_services.customize.popover_open = true;
    let mut rt = rune::Runtime::new(
        state,
        |s, _| {
            rune::el().full_width().full_height().children(popover_view(
                s,
                360.0,
                false,
                false,
                &[RightPanelTab::Status],
                &[SECTION_TOKENS, SECTION_MCP, SECTION_PLUGINS],
            ))
        },
        (360.0, 500.0),
        rune::Env::new(false, 1.0),
    );
    rt.frame(0.02);
    let (x, y) = rt.find("customize-section-tokens").unwrap();
    let (end_x, end_y) = rt.find("customize-section-plugins").unwrap();
    rt.pointer_down(x, y);
    rt.frame(0.02);
    rt.pointer_move(end_x, end_y);
    rt.frame(0.02);
    rt.pointer_up(end_x, end_y);
    rt.frame(0.02);
    let config = current();
    assert!(config.is_section_hidden(SECTION_TOKENS));
    assert!(config.is_section_hidden(SECTION_MCP));
    assert!(!config.is_section_hidden(SECTION_PLUGINS));
    reset();
}

#[test]
fn keyboard_escape_from_customization_popover_restores_visible_focus_on_toggle() {
    let mut s = crate::init();
    crate::gallery::shell::fixture(&mut s);
    let mut rt = rune::Runtime::new(s, crate::view, (1400.0, 880.0), rune::Env::new(false, 1.0));
    rt.poll = Some(crate::shell::status_services::poll);
    rt.on_key = Some(crate::shell::keys);
    for _ in 0..6 {
        rt.frame(1.0 / 60.0);
    }

    // Open customization popover via keyboard so keyboard focus visibility is active.
    rt.update(|_, tx| tx.focus("right-panel-customize-toggle", true));
    rt.frame(1.0 / 60.0);
    let enter: rune::KeyEvent = rune::Key::Enter.into();
    rt.key(enter.clone());
    rt.key_up(enter);
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        rt.state.status_services.customize.popover_open,
        "Enter on customize toggle must open customization popover"
    );
    assert!(rt.find("right-panel-customization-popover").is_some());

    // Dismiss via Escape and verify focus returns to the toggle with visible focus ring.
    let esc: rune::KeyEvent = rune::Key::Escape.into();
    rt.key(esc.clone());
    rt.key_up(esc);
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        !rt.state.status_services.customize.popover_open,
        "Escape must dismiss customization popover"
    );
    assert!(rt.find("right-panel-customization-popover").is_none());
    let mut focused = None;
    let mut focus_visible = false;
    rt.update(|_, tx| {
        focused = tx.focused().map(str::to_owned);
        focus_visible = tx.focus_visible();
    });
    assert_eq!(
        focused.as_deref(),
        Some("right-panel-customize-toggle"),
        "Escape must return focus to right-panel-customize-toggle"
    );
    assert!(
        focus_visible,
        "Escape from customization popover must preserve focus_visible() == true"
    );
}

#[test]
fn disabling_missions_requires_confirmation_while_enabling_toggles_directly() {
    reset();
    let mut state = crate::init();
    state.status_services.customize.popover_open = true;
    let mut rt = rune::Runtime::new(
        state,
        |s, _| {
            crate::strings::with_locale("en", || {
                rune::el().full_width().full_height().children(popover_view(
                    s,
                    360.0,
                    false,
                    false,
                    &[
                        RightPanelTab::Status,
                        RightPanelTab::Files,
                        RightPanelTab::Missions,
                    ],
                    &[SECTION_TOKENS, SECTION_MCP],
                ))
            })
        },
        (360.0, 560.0),
        rune::Env::new(false, 1.0),
    );
    rt.frame(0.02);

    // Clicking Missions while visible opens the disable confirmation dialog without hiding it.
    let (x, y) = rt.find("customize-tab-missions").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    assert!(
        !current().is_tab_hidden("missions"),
        "Missions must remain enabled until confirmation is accepted"
    );
    assert!(
        rt.find("customize-missions-disable-confirm-dialog")
            .is_some()
    );
    let expected_copy =
        crate::strings::with_locale("en", || t("missions.activation.disableConfirm").to_owned());
    assert!(
        rt.accessibility_json().to_string().contains(&expected_copy),
        "confirmation dialog must display missions.activation.disableConfirm"
    );

    // Cancel dismisses the dialog and keeps Missions enabled.
    let (cx, cy) = rt.find("customize-missions-disable-cancel").unwrap();
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    rt.frame(0.02);
    assert!(
        rt.find("customize-missions-disable-confirm-dialog")
            .is_none()
    );
    assert!(!current().is_tab_hidden("missions"));

    // Reopen and confirm -> hides Missions and closes the confirmation dialog.
    let (x, y) = rt.find("customize-tab-missions").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    let (ok_x, ok_y) = rt.find("customize-missions-disable-confirm").unwrap();
    rt.pointer_down(ok_x, ok_y);
    rt.pointer_up(ok_x, ok_y);
    rt.frame(0.02);
    assert!(
        rt.find("customize-missions-disable-confirm-dialog")
            .is_none()
    );
    assert!(current().is_tab_hidden("missions"));

    // Re-enabling Missions toggles directly without a confirmation dialog.
    let (x, y) = rt.find("customize-tab-missions").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    assert!(
        rt.find("customize-missions-disable-confirm-dialog")
            .is_none()
    );
    assert!(!current().is_tab_hidden("missions"));

    reset();
}
