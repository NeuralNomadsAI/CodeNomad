use super::{Preferences, preferences::behavior::GeneralToggle};
use crate::strings::{locale, t};
use rune::{El, col};
use rune_theme_codenomad::{Space, info_trigger, layout::Layout, settings as chrome};
use std::{cell::RefCell, rc::Rc};

const BEFORE_PERMISSIONS: [GeneralToggle; 4] = [
    GeneralToggle::MessageTimeline,
    GeneralToggle::ScrollControlsInTimelineCorner,
    GeneralToggle::DiffViewMode,
    GeneralToggle::AutoExpandActiveSubsessions,
];

#[derive(Default)]
pub(super) struct General {
    help_open: super::ExternalLink,
}

impl General {
    pub fn close(&mut self) {
        self.help_open.clear();
    }

    pub fn view<S: 'static>(
        &self,
        shared: &Rc<RefCell<Preferences>>,
        native: bool,
        access: fn(&mut S) -> &mut Self,
    ) -> El {
        let prefs = shared.borrow();
        let unavailable = !prefs.locale_ready() || !prefs.can_retry();
        let toggle_row = |toggle: GeneralToggle| {
            let title = t(toggle.title_key());
            let checked = prefs
                .general_toggle(toggle)
                .unwrap_or_else(|| toggle.default_value());
            let pending = prefs.general_toggle_pending(toggle);
            let info = toggle.help().map(|(info_key, page)| {
                let url = format!("https://codenomad.neuralnomadsai.org/{}/{page}", locale());
                info_trigger::link(title, t(info_key), move |s: &mut S, tx| {
                    access(s)
                        .help_open
                        .open(&url, tx, move |s| Some(&mut access(s).help_open));
                })
                .key(format!("behavior-help-{}", toggle.key()))
            });
            let owner = shared.clone();
            let control = rune_theme_codenomad::selection_controls::Checkbox::cell(title, checked)
                .disabled(unavailable)
                .on_toggle(move |_: &mut S| {
                    let mut prefs = owner.borrow_mut();
                    if let Some(current) = prefs.general_toggle(toggle) {
                        prefs.set_general_toggle(toggle, !current);
                    }
                })
                .build()
                .busy(pending)
                .key(format!("behavior-{}", toggle.key()));
            chrome::setting_row_with_info(title, info, control)
        };

        let title = t("settings.behavior.newConversationPermissions.title");
        let checked = prefs.new_conversation_permissions() == "autonomous";
        let pending = prefs.new_conversation_permissions_pending();
        let hint = t("settings.behavior.newConversationPermissions.info");
        let help = format!(
            "https://codenomad.neuralnomadsai.org/{}/permissions.html#conversation-mode",
            locale()
        );
        let info = info_trigger::link(title, hint, move |s: &mut S, tx| {
            access(s)
                .help_open
                .open(&help, tx, move |s| Some(&mut access(s).help_open));
        })
        .key("behavior-help-newConversationPermissions");
        let owner = shared.clone();
        let permissions_control =
            rune_theme_codenomad::selection_controls::Checkbox::cell(title, checked)
                .disabled(unavailable)
                .on_toggle(move |_: &mut S| {
                    let mut prefs = owner.borrow_mut();
                    let next = if prefs.new_conversation_permissions() == "autonomous" {
                        "supervised"
                    } else {
                        "autonomous"
                    };
                    prefs.set_new_conversation_permissions(next);
                })
                .build()
                .busy(pending)
                .key("behavior-newConversationPermissions");
        let mut rows: Vec<El> = BEFORE_PERMISSIONS.into_iter().map(&toggle_row).collect();
        rows.push(chrome::setting_row_with_info(
            title,
            Some(info),
            permissions_control,
        ));
        rows.push(toggle_row(GeneralToggle::FollowUpBehavior));
        rows.push(toggle_row(GeneralToggle::ConfirmMissionDelete));
        if native {
            rows.push(toggle_row(GeneralToggle::KeepComputerAwake));
        }
        chrome::card(
            col()
                .full_width()
                .separate(Space::Sm)
                .child(chrome::divided_rows(rows))
                .children(prefs.new_conversation_permissions_failed().then(|| {
                    rune_theme_codenomad::feedback::inline_error(t(
                        "settings.behavior.newConversationPermissions.saveFailed",
                    ))
                }))
                .children(self.help_open.failed().then(|| {
                    rune_theme_codenomad::feedback::inline_error(t("commands.openHelp.failed"))
                })),
        )
        .key("general-behavior")
    }
}
