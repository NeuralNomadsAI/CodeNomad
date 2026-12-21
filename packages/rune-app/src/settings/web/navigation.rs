use super::super::{
    Preferences,
    providers::Target,
    responsive::{Section, resolve_requested_section},
};
use super::{AfterPaletteSave, Panel, close::request_close_panel};
use crate::{State, strings::t};
use rune::El;

pub(in crate::settings) fn entry(s: &State, touch: bool, skip_tab: bool) -> El {
    rune_theme_codenomad::tabs::BarAction::Settings
        .disclosure(touch, t("settings.title"), s.settings.web.shown(), toggle)
        .tab_index(if skip_tab { -1 } else { 0 })
        .key("open-preferences")
}

fn toggle(s: &mut State) {
    if s.settings.web.shown() {
        let mut prefs = s.settings.shared.borrow_mut();
        request_close_panel(&mut s.settings.web, &mut prefs);
    } else {
        open_panel(s);
    }
}

pub(in crate::settings) fn open(s: &mut State) {
    open_panel(s);
}

fn open_panel(s: &mut State) {
    s.shell.leave_project();
    let target = Target::capture(s);
    let opener = super::super::missions::opener_directory(s);
    #[cfg(mobile)]
    let seen_store = s.workspace.as_ref().and_then(|ui| ui.native_window_store());
    let mut prefs = s.settings.shared.borrow_mut();
    prefs.missions.capture_opener(opener, target.as_ref());
    prefs.provider_target = target;
    #[cfg(mobile)]
    {
        prefs.memory.bind_seen(seen_store);
        if !s.settings.web.shown && prefs.backend.is_some() {
            prefs.refresh();
        }
    }
    s.settings.web.narrow.seed_width(s.window_size[0]);
    s.settings
        .web
        .narrow
        .seed_touch(compact_touch(s.shell.touch()));
    s.settings.web.narrow.close_picker();
    s.settings.web.save_warning = false;
    #[cfg(not(target_arch = "wasm32"))]
    {
        s.settings.web.closing_drain = None;
    }
    prefs.show_memory(s.settings.web.section == Section::General);
    prefs.show_sidecars(s.settings.web.section == Section::SideCars);
    if s.settings.web.section == Section::Notifications {
        s.settings.web.push.mark_dirty();
    }
    s.settings.web.shown = true;
    (s.wake)();
}

pub(super) fn compact_touch(touch: bool) -> bool {
    touch && cfg!(any(mobile, test))
}

pub(in crate::settings) fn open_providers(s: &mut State) {
    open_section(s, Section::Providers);
}

pub(in crate::settings) fn open_remote(s: &mut State) {
    open_section(s, Section::Remote);
}

pub(in crate::settings) fn open_sidecars(s: &mut State) {
    open_section(s, Section::SideCars);
}

pub(in crate::settings) fn open_opencode(s: &mut State) {
    open_section(s, Section::OpenCode);
}

pub(in crate::settings) fn open_info(s: &mut State) {
    open_section(s, Section::Info);
}

pub(in crate::settings) fn open_notifications(s: &mut State) {
    open_section(s, Section::Notifications);
}

#[cfg(any(target_arch = "wasm32", mobile))]
pub(in crate::settings) fn open_voice(s: &mut State) {
    open_section(s, Section::Voice);
}

fn open_section(s: &mut State, requested: Section) {
    let panel = &mut s.settings.web;
    if panel.is_closing() {
        return;
    }
    panel.deferred_open = None;
    let (allowed, defer_local) = {
        let prefs = s.settings.shared.borrow();
        let allowed = panel.can_open_section(&prefs, requested);
        let defer = !allowed
            && matches!(requested, Section::Remote | Section::OpenCode)
            && prefs.backend.is_some()
            && !panel.scope.local_unsupported(&prefs)
            && !panel.scope.local_failed(&prefs);
        (allowed, defer)
    };
    let target = resolve_requested_section(requested, allowed);
    if target != panel.section
        && (panel.config_files.busy()
            || panel.memory_editor.busy()
            || panel.memory_editor.has_unsaved()
            || s.settings.shared.borrow().memory.has_pending_entry_write())
    {
        open_panel(s);
        return;
    }
    if defer_local {
        panel.deferred_open = Some(requested);
    }
    if target != panel.section {
        let prefs = s.settings.shared.borrow();
        if panel.general.busy(&prefs) {
            panel.after_palette_save =
                Some((prefs.binding_epoch(), AfterPaletteSave::Section(target)));
            drop(prefs);
            open_panel(s);
            return;
        }
        drop(prefs);
        if panel.general.dirty() {
            panel.pending_section = Some(target);
            open_panel(s);
            return;
        }
        let mut prefs = s.settings.shared.borrow_mut();
        apply_web_section(panel, &mut prefs, target);
    }
    open_panel(s);
}

pub(super) fn select_web_section(s: &mut State, section: Section, tx: Option<&mut rune::Tx>) {
    let panel = &mut s.settings.web;
    if panel.is_closing() {
        return;
    }
    if let Some(tx) = tx {
        panel.narrow.close_picker_focus(tx);
    } else {
        panel.narrow.close_picker();
    }
    let mut prefs = s.settings.shared.borrow_mut();
    if !panel.shown
        || (section == Section::Stats && !super::super::stats::supported(&prefs))
        || (matches!(
            section,
            Section::OpenCode | Section::Remote | Section::Servers
        ) && !panel.can_open_section(&prefs, section))
        || (section == Section::ConfigFiles
            && !panel.can_open_section(&prefs, Section::ConfigFiles))
    {
        return;
    }
    if section != panel.section
        && (panel.config_files.busy()
            || panel.memory_editor.busy()
            || panel.memory_editor.has_unsaved()
            || prefs.memory.has_pending_entry_write())
    {
        return;
    }
    panel.deferred_open = None;
    if section != panel.section {
        if panel.general.busy(&prefs) {
            panel.after_palette_save =
                Some((prefs.binding_epoch(), AfterPaletteSave::Section(section)));
            return;
        }
        if panel.general.dirty() {
            panel.pending_section = Some(section);
            return;
        }
        apply_web_section(panel, &mut prefs, section);
    } else if !panel.narrow.is_narrow() {
        apply_web_section(panel, &mut prefs, section);
    }
}

pub(super) fn apply_web_section(panel: &mut Panel, prefs: &mut Preferences, section: Section) {
    panel.notification_sweep = Default::default();
    panel.section = section;
    panel.transcript_picker = None;
    panel.recording_shortcut = false;
    panel.shortcut_capture = Default::default();
    if section != Section::OpenCode {
        prefs.hide_opencode();
        panel.logging.close();
        panel.opencode.suspend();
    }
    if panel.section != Section::Providers {
        panel.catalog.suspend();
    }
    if panel.section != Section::Missions {
        panel.missions.close();
    }
    if panel.section != Section::Voice {
        panel.speech.close();
        prefs.show_speech(false);
    }
    if panel.section != Section::Servers {
        panel.servers.close();
    }
    prefs.show_sidecars(panel.section == Section::SideCars);
    if panel.section != Section::SideCars {
        panel.sidecars.close();
    }
    if panel.section != Section::Remote {
        panel.remote.close();
    }
    if panel.section != Section::Info {
        panel.info.close();
    }
    if panel.section == Section::Notifications {
        panel.push.mark_dirty();
    }
    panel.general.close();
    panel.advanced_help = None;
    panel.notification_info = None;
    panel.behavior.close();
    if panel.section != Section::General && !panel.memory_editor.has_unsaved() {
        panel.memory_editor.close();
    }
    panel.memory_help.clear();
    prefs.show_memory(panel.section == Section::General);
}

pub(super) fn open_remote_from_info(s: &mut State) {
    let prefs = s.settings.shared.borrow();
    let panel = &mut s.settings.web;
    if panel.shown
        && !panel.is_closing()
        && panel.section == Section::Info
        && panel.remote_ready(&prefs)
    {
        panel.info.close();
        panel.section = Section::Remote;
        panel.narrow.close_picker();
    }
}
