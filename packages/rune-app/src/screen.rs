use crate::State;
use rune::edit::TextEdit;
use std::rc::Rc;

pub enum Screen<L> {
    Launcher(Box<L>),
    Chat { launcher: Option<Box<L>> },
}
impl<L> Screen<L> {
    pub fn launcher(&self) -> Option<&L> {
        match self {
            Self::Launcher(l) => Some(l),
            Self::Chat { launcher } => launcher.as_deref(),
        }
    }
    pub fn launcher_mut(&mut self) -> Option<&mut L> {
        match self {
            Self::Launcher(l) => Some(l),
            Self::Chat { launcher } => launcher.as_deref_mut(),
        }
    }
    pub fn is_launcher(&self) -> bool {
        matches!(self, Self::Launcher(_))
    }
    pub fn show_launcher(&mut self) {
        let previous = std::mem::replace(self, Self::Chat { launcher: None });
        *self = match previous {
            Self::Launcher(l) | Self::Chat { launcher: Some(l) } => Self::Launcher(l),
            other => other,
        };
    }
    pub fn show_chat(&mut self) {
        let previous = std::mem::replace(self, Self::Chat { launcher: None });
        *self = Self::Chat {
            launcher: match previous {
                Self::Launcher(l) => Some(l),
                Self::Chat { launcher } => launcher,
            },
        };
    }
}
/// What the fields, menus and panels on screen belong to.
#[derive(PartialEq)]
pub(crate) struct Surface {
    chat: bool,
    server: String,
    folder: String,
    session: Option<String>,
}
#[derive(Clone)]
pub enum Editor {
    Address,
    Password,
    ServerUsername,
    ServerPairing,
    #[cfg(not(target_arch = "wasm32"))]
    DirectUsername,
    #[cfg(not(target_arch = "wasm32"))]
    DirectPassword,
    Title,
    Search,
    Agent,
    Model,
    Composer,
    Reason(String),
    Form((String, String)),
    Custom((String, String)),
    DirectForm((String, String)),
    DirectCustom((String, String)),
}
pub fn edit(scope: &Rc<()>, target: Editor) -> impl Fn(&mut State) -> &mut TextEdit + 'static {
    let scope = scope.clone();
    move |s| s.editor(&scope, target.clone())
}
pub fn action(scope: &Rc<()>, run: impl Fn(&mut State) + 'static) -> impl Fn(&mut State) + 'static {
    let scope = scope.clone();
    move |s| {
        if s.current_scope(&scope) {
            crate::strings::with_locales(
                s.settings.app_locale(),
                s.settings.format_locale_override(),
                || run(s),
            );
        }
    }
}
pub fn action_tx(
    scope: &Rc<()>,
    run: impl Fn(&mut State, &mut rune::Tx) + 'static,
) -> impl Fn(&mut State, &mut rune::Tx) + 'static {
    let scope = scope.clone();
    move |s, tx| {
        if s.current_scope(&scope) {
            crate::strings::with_locales(
                s.settings.app_locale(),
                s.settings.format_locale_override(),
                || run(s, tx),
            );
        }
    }
}
impl State {
    pub fn renew_scope(&mut self) {
        self.transcript_display.messages.cancel_revert_read();
        self.transcript_display.pictures.dismiss_overlays();
        self.input_scope = Rc::new(());
        self.panel_scripts.forget_pending();
        self.titlebar_menu.dismiss();
        self.composer.forget_focus();
        self.composer.menu = Default::default();
        self.composer.agent_picker = None;
        self.composer.agent_search = TextEdit::new("");
        self.composer.thinking_picker = None;
        self.composer.model_picker_active = None;
        self.composer.pre_session.close_picker();
        self.composer.device.cancel_pending_input();
        if let Some(a) = self.agent.as_mut() {
            a.close_picker();
            a.clear_rendered_request();
        }
        if let Some(l) = self.screen.launcher_mut() {
            l.recent_menu = Default::default();
            l.open_recent_menu = None;
        }
        self.command_palette.dismiss();
        self.tab_rename.dismiss();
        self.temporary.dismiss_dialog();
        self.blank_cleanup.dismiss_dialog();
        self.workspace_open.cancel();
        #[cfg(target_arch = "wasm32")]
        self.rotate_composer_input();
        self.surface = self.surface();
    }
    /// Renews the scope when the screen moved. A conversation bound again, by a reconnection or
    /// after a replaced server, keeps its fields, menus and panels.
    pub(crate) fn renew_scope_if_moved(&mut self) {
        if self.surface_moved() {
            return self.renew_scope();
        }
        self.transcript_display.messages.cancel_revert_read();
        if let Some(a) = self.agent.as_mut() {
            a.clear_rendered_request();
        }
    }
    pub(crate) fn surface_moved(&self) -> bool {
        self.surface.is_none() || self.surface != self.surface()
    }
    fn surface(&self) -> Option<Surface> {
        let launcher = self.screen.launcher()?;
        if self.launcher_replaces_project() {
            return None;
        }
        Some(Surface {
            chat: !self.screen.is_launcher(),
            server: launcher.server_id.clone()?,
            folder: launcher.project.as_ref()?.path.clone(),
            session: crate::workspace::active_session(self).map(str::to_owned),
        })
    }
    #[cfg(target_arch = "wasm32")]
    pub fn rotate_composer_input(&mut self) {
        // The web clipboard binds deferred images to the focused field's Rune path.
        self.web_composer_input_epoch = self.web_composer_input_epoch.wrapping_add(1);
    }
    pub fn current_scope(&self, scope: &Rc<()>) -> bool {
        Rc::ptr_eq(&self.input_scope, scope)
    }
    pub(crate) fn no_session_composer_active(&self) -> bool {
        #[cfg(target_arch = "wasm32")]
        if crate::platform::pairing::required(self) {
            return false;
        }
        matches!(
            &self.screen,
            Screen::Launcher(l) if l.project.is_some() && !l.authentication_required
        ) && crate::workspace::active_session(self).is_none()
            && self.commands.is_none()
            && !crate::git::has_preview(self)
            && self.files.as_ref().is_none_or(|ui| !ui.has_preview())
            && !crate::workspace::mission_has_reader(self)
    }
    pub(crate) fn composer_active(&self) -> bool {
        !self.screen.is_launcher() || self.no_session_composer_active()
    }
    pub(crate) fn composer_editing_locked(&self) -> bool {
        self.composer.editing_locked() || self.pending_auto_session.is_some()
    }
    pub(crate) fn launcher_replaces_project(&self) -> bool {
        self.screen
            .launcher()
            .is_some_and(|l| l.authentication_required && !l.renewing_managed_session())
            || matches!(&self.screen, Screen::Launcher(l) if l.project.is_none())
    }
    pub(crate) fn pending_selection(&self) -> Option<(&str, &str)> {
        self.screen
            .launcher()?
            .visible_pending_selection(self.notifications.navigation_ticket())
    }
    pub fn show_launcher(&mut self) {
        self.screen.show_launcher();
        self.tool_diff_preferences.reset_history_size();
        self.renew_scope();
    }
    pub fn show_chat(&mut self) {
        self.screen.show_chat();
        self.renew_scope_if_moved();
    }
    pub fn editor(&mut self, scope: &Rc<()>, target: Editor) -> &mut TextEdit {
        *self.rejected_edit = TextEdit::new("");
        if !self.current_scope(scope) {
            return &mut self.rejected_edit;
        }
        let edit = match target {
            #[cfg(not(target_arch = "wasm32"))]
            Editor::DirectUsername => Some(&mut self.direct_authentication.username),
            #[cfg(not(target_arch = "wasm32"))]
            Editor::DirectPassword => Some(&mut self.direct_authentication.password),
            Editor::Address | Editor::Password | Editor::Title | Editor::Search => {
                if let Some(l) = self.screen.launcher_mut()
                    && (matches!(target, Editor::Title | Editor::Search)
                        || l.project.is_none()
                        || matches!(target, Editor::Password) && l.authentication_required
                        || matches!(target, Editor::Address)
                            && l.authentication_required
                            && l.is_paired_session())
                {
                    Some(match target {
                        Editor::Address => &mut l.address,
                        Editor::Password => &mut l.password,
                        Editor::Title => &mut l.title,
                        _ => &mut l.search,
                    })
                } else {
                    None
                }
            }
            Editor::ServerUsername | Editor::ServerPairing => self
                .screen
                .launcher_mut()
                .and_then(|l| l.saved_server.as_mut())
                .map(|selected| {
                    if matches!(target, Editor::ServerUsername) {
                        &mut selected.username
                    } else {
                        &mut selected.pairing
                    }
                }),
            Editor::Agent => Some(&mut self.composer.agent_search),
            Editor::Model => {
                if self.agent.is_some() {
                    self.agent.as_mut().map(|a| &mut *a.search)
                } else if self.no_session_composer_active() {
                    Some(&mut self.composer.pre_session.search)
                } else {
                    None
                }
            }
            Editor::Composer => {
                if self.composer_active() && !self.composer_editing_locked() {
                    self.composer.sync_draft_epoch(&self.draft);
                    Some(&mut self.draft)
                } else {
                    None
                }
            }
            Editor::Reason(id) => self.agent.as_mut().and_then(|a| a.reasons.get_mut(&id)),
            Editor::Form(id) => self
                .agent
                .as_mut()
                .filter(|a| !a.forms_mutating())
                .and_then(|a| a.drafts.get_mut(&id))
                .map(|d| d.editor()),
            Editor::Custom(id) => self
                .agent
                .as_mut()
                .filter(|a| !a.forms_mutating())
                .and_then(|a| {
                    a.reconcile_custom_focus();
                    a.drafts
                        .get_mut(&id)
                        .filter(|d| !d.oversized_multiselect_default)
                        .map(|d| {
                            d.custom_was_focused = true;
                            d.custom_editor()
                        })
                }),
            Editor::DirectForm(id) => {
                let forms = &mut self.shell.direct.forms;
                (!forms.is_sending(&id.0))
                    .then(|| forms.draft_mut(&id))
                    .flatten()
                    .map(|d| d.editor())
            }
            Editor::DirectCustom(id) => {
                let forms = &mut self.shell.direct.forms;
                (!forms.is_sending(&id.0))
                    .then(|| forms.custom_draft_mut(&id))
                    .flatten()
                    .filter(|d| !d.oversized_multiselect_default)
                    .map(|d| d.custom_editor())
            }
        };
        edit.unwrap_or(&mut self.rejected_edit)
    }
}
