mod header;
mod header_menu;
pub(crate) use header_menu::TRIGGER as HEADER_MENU_TRIGGER;

use super::{panel_keys, right_panel, sidebar};
use crate::{State, strings};
use rune::{El, Tx};
use rune_theme_codenomad::{
    layout::{self, Layout},
    shell::{
        self, CENTER_MIN, PANEL_DEFAULT, PANEL_MIN,
        icons::{LEFT, RIGHT},
    },
    status_panel,
};
const KEYS: [&str; 2] = ["sessions-panel-toggle", "right-panel-toggle"];
const LABELS: [&str; 2] = ["window.menu.leftPanel", "window.menu.rightPanel"];
const REGIONS: [&str; 2] = ["sessions-panel", "right-panel"];

#[derive(Clone, Copy, Debug)]
struct ActivePanelResize {
    index: usize,
    drag: shell::SplitterDrag,
    restore_preferred: f32,
}

pub struct Panels {
    width: f32,
    preferred: [f32; 2],
    right_width_initialized: bool,
    pub wanted: [Option<[bool; 2]>; 2],
    pub(crate) file_wrap: bool,
    touch: bool,
    portrait: bool,
    touch_initialized: bool,
    started_portrait: bool,
    touch_viewport: Option<(f32, f32)>,
    portrait_width: Option<f32>,
    screen_portrait: Option<bool>,
    floating: Option<usize>,
    floating_epoch: u64,
    resizing: Option<ActivePanelResize>,
    pub(crate) header_menu_open: bool,
    pub(crate) tab_strip_menu_open: bool,
    pub(crate) project_picker_open: bool,
    pub(crate) pending_header_palette: bool,
    pub(crate) directory_browser: Box<super::directory_browser::Browser>,
    pub(crate) direct: Box<super::direct::Host>,
    pub(crate) context_inspector: Box<super::context_inspector::Host>,
    pub(crate) new_instance_launcher: Box<super::new_instance_launcher::LauncherMenu>,
    pub(crate) worktree_dialogs: Box<super::worktree_dialogs::Host>,
    pub(crate) tab_strip: rune_theme_codenomad::tabs::scroll::TabStripState,
    pub(super) status_hints: status_panel::Hints,
    #[cfg(target_arch = "wasm32")]
    orientation_watch: Option<super::web_orientation::Watch>,
    #[cfg(target_arch = "wasm32")]
    orientation_watch_attempted: bool,
    #[cfg(test)]
    pub(crate) touch_override: bool,
    #[cfg(test)]
    pub(super) test_orientation_pending: Option<Option<bool>>,
}
impl Default for Panels {
    fn default() -> Self {
        Self {
            width: 0.0,
            preferred: PANEL_DEFAULT,
            right_width_initialized: false,
            wanted: [None; 2],
            file_wrap: false,
            touch: false,
            portrait: false,
            touch_initialized: false,
            started_portrait: false,
            touch_viewport: None,
            portrait_width: None,
            screen_portrait: None,
            floating: None,
            floating_epoch: 0,
            resizing: None,
            header_menu_open: false,
            tab_strip_menu_open: false,
            project_picker_open: false,
            pending_header_palette: false,
            directory_browser: Box::default(),
            direct: Box::default(),
            context_inspector: Box::default(),
            new_instance_launcher: Box::default(),
            worktree_dialogs: Box::default(),
            tab_strip: rune_theme_codenomad::tabs::scroll::TabStripState::default(),
            status_hints: status_panel::Hints::default(),
            #[cfg(target_arch = "wasm32")]
            orientation_watch: None,
            #[cfg(target_arch = "wasm32")]
            orientation_watch_attempted: false,
            #[cfg(test)]
            touch_override: false,
            #[cfg(test)]
            test_orientation_pending: None,
        }
    }
}
impl Panels {
    pub(crate) fn width(&self) -> f32 {
        self.width
    }

    pub(crate) fn is_portrait(&self) -> bool {
        self.portrait
    }

    pub(crate) fn panel_width(&self, index: usize) -> f32 {
        if self.floating == Some(index) {
            self.floating_width(index)
        } else {
            self.docked(self.wanted())[index].unwrap_or(self.preferred[index])
        }
    }

    fn floating_width(&self, index: usize) -> f32 {
        if self.width > 0.0 {
            self.width
        } else {
            PANEL_DEFAULT[index]
        }
    }

    /// Whether a finger drives the window; views take the size of their controls as `touch`.
    pub(crate) fn touch(&self) -> bool {
        self.touch
    }

    pub fn restore_widths(&mut self, widths: [Option<u16>; 2]) -> bool {
        let mut changed = false;
        for (i, width) in widths.into_iter().enumerate() {
            if let Some(width) = width {
                let clamped = f32::from(width)
                    .clamp(PANEL_MIN[i], f32::from(crate::workspace::MAX_PANEL_WIDTH));
                if (self.preferred[i] - clamped).abs() >= 0.5 {
                    self.preferred[i] = clamped;
                    changed = true;
                }
                self.right_width_initialized |= i == 1;
            }
        }
        changed
    }
    fn wanted(&self) -> [bool; 2] {
        let default = !self.portrait && !(self.touch && self.started_portrait);
        self.wanted[usize::from(self.portrait)].unwrap_or([default; 2])
    }
    fn set_wanted(&mut self, index: usize, open: bool) {
        let mut wanted = self.wanted();
        wanted[index] = open;
        self.wanted[usize::from(self.portrait)] = Some(wanted);
    }
    fn docked(&self, wanted: [bool; 2]) -> [Option<f32>; 2] {
        let room = (self.width - CENTER_MIN).max(0.0);
        let [left, right] = self.preferred;
        [
            (wanted[0] && room >= PANEL_MIN[0]).then_some(room.min(left)),
            (wanted[1] && room >= PANEL_MIN[1] + if wanted[0] { left } else { 0.0 })
                .then_some(right.min(room - if wanted[0] { left } else { 0.0 })),
        ]
    }

    pub(crate) fn docked_left(&self) -> bool {
        self.floating != Some(0) && self.docked(self.wanted())[0].is_some()
    }

    fn has_room(&self, index: usize) -> bool {
        let mut wanted = self.wanted();
        wanted[index] = true;
        self.docked(wanted)[index].is_some()
    }

    fn resolve_portrait(
        &mut self,
        width: f32,
        height: f32,
        touch: bool,
        screen_portrait: Option<bool>,
    ) -> bool {
        if !touch || width <= 0.0 || height <= 0.0 {
            self.touch_viewport = None;
            return false;
        }
        let previous = self.touch_viewport.replace((width, height));
        let Some((prev_w, prev_h)) = previous else {
            if screen_portrait.is_some() {
                self.screen_portrait = screen_portrait;
            }
            return width <= height;
        };
        if (width - prev_w).abs() < 1.0 {
            if !self.portrait && screen_portrait == Some(true) {
                self.screen_portrait = Some(true);
                return true;
            }
            return self.portrait || width <= height;
        }
        let screen_changed = screen_portrait.is_some() && screen_portrait != self.screen_portrait;
        if screen_portrait.is_some() {
            self.screen_portrait = screen_portrait;
        }
        // Rotation can report portrait before the narrower viewport arrives with the IME open.
        if screen_changed || (self.portrait && width < prev_w && screen_portrait == Some(true)) {
            return screen_portrait.unwrap_or(width <= height);
        }
        if !self.portrait
            && width < prev_w
            && height > prev_h
            && self
                .portrait_width
                .is_some_and(|pw| (width - pw).abs() < 1.0)
        {
            return true;
        }
        width <= height
    }

    pub(super) fn measure(
        &mut self,
        width: f32,
        height: f32,
        touch: bool,
        panel_overlay_open: bool,
        tx: &mut Tx,
    ) -> Option<usize> {
        #[cfg(target_arch = "wasm32")]
        let screen_portrait = web_screen_portrait();
        #[cfg(not(target_arch = "wasm32"))]
        let screen_portrait = None;
        self.measure_with_screen_and_overlay(
            width,
            height,
            touch,
            screen_portrait,
            panel_overlay_open,
            tx,
        )
    }

    pub(super) fn poll(
        &mut self,
        wake: &rune::Waker,
        panel_overlay_open: bool,
        tx: &mut Tx,
    ) -> (bool, Option<usize>) {
        let _ = (wake, panel_overlay_open);
        let tab_scroll_changed = self.tab_strip.poll_scroll(tx);
        #[cfg(target_arch = "wasm32")]
        {
            if !self.orientation_watch_attempted {
                self.orientation_watch_attempted = true;
                self.orientation_watch = super::web_orientation::Watch::new(wake.clone());
            }
            if self
                .orientation_watch
                .as_ref()
                .is_some_and(super::web_orientation::Watch::take_changed)
                && self.touch
                && let Some((width, height)) = self.touch_viewport
            {
                let dismissed = self.measure_with_screen_and_overlay(
                    width,
                    height,
                    true,
                    web_screen_portrait(),
                    panel_overlay_open,
                    tx,
                );
                return (true, dismissed);
            }
        }
        #[cfg(test)]
        if let Some(screen_portrait) = self.test_orientation_pending.take()
            && self.touch
            && let Some((width, height)) = self.touch_viewport
        {
            let dismissed = self.measure_with_screen_and_overlay(
                width,
                height,
                true,
                screen_portrait,
                panel_overlay_open,
                tx,
            );
            return (true, dismissed);
        }
        (tab_scroll_changed, None)
    }

    fn measure_with_screen_and_overlay(
        &mut self,
        width: f32,
        height: f32,
        touch: bool,
        screen_portrait: Option<bool>,
        panel_overlay_open: bool,
        tx: &mut Tx,
    ) -> Option<usize> {
        if width > 0.0 && !self.right_width_initialized {
            self.preferred[1] = shell::default_right_panel(width);
            self.right_width_initialized = true;
        }
        let prev_floating = self.floating;
        let sessions_were_visible = self.visible(0);
        self.width = width;
        if !crate::breakpoints::tab_strip_actions_collapsed(width) {
            self.tab_strip_menu_open = false;
        }
        self.touch = touch;
        let touch = layout::touch_sizes(touch);
        let portrait = self.resolve_portrait(width, height, touch, screen_portrait);
        if touch && width > 0.0 && height > 0.0 && !self.touch_initialized {
            self.touch_initialized = true;
            self.started_portrait = portrait;
            self.portrait = portrait;
            if portrait {
                self.portrait_width = Some(width);
            }
        } else if portrait != self.portrait {
            self.portrait = portrait;
            if touch && portrait {
                self.portrait_width = Some(width);
            }
            if let Some(index) = self.floating.take()
                && (tx.focus_within(REGIONS[index]) || (index == 1 && panel_overlay_open))
            {
                tx.focus_when_shown(KEYS[index], tx.focus_visible());
            }
            self.resizing = None;
        } else if touch && portrait {
            self.portrait_width = Some(width);
        }
        if !touch {
            self.portrait_width = None;
            self.screen_portrait = None;
        }
        if !crate::breakpoints::compact_project_tabs(width, touch, self.portrait) {
            self.project_picker_open = false;
        }
        self.dock_floating();
        if sessions_were_visible
            && !self.visible(0)
            && [
                REGIONS[0],
                "session-archive-filter-content",
                "session-sort-filter-content",
                "session-worktree-filter-content",
            ]
            .iter()
            .any(|key| tx.focus_within(key))
        {
            tx.focus_when_shown(KEYS[0], tx.focus_visible());
        }
        if self
            .resizing
            .is_some_and(|active| !self.visible(active.index))
        {
            self.resizing = None;
        }
        tx.instant();
        prev_floating.filter(|&index| self.floating != Some(index))
    }

    pub fn visible(&self, index: usize) -> bool {
        self.docked(self.wanted())[index].is_some() || self.floating == Some(index)
    }

    pub(crate) fn has_menu_open(&self) -> bool {
        self.header_menu_open || self.tab_strip_menu_open || self.project_picker_open
    }

    fn toggle(&mut self, index: usize, tx: &mut Tx) {
        self.header_menu_open = false;
        self.tab_strip_menu_open = false;
        self.project_picker_open = false;
        self.pending_header_palette = false;
        if self.floating == Some(index) {
            self.close_floating(tx);
        } else if self.docked(self.wanted())[index].is_some() {
            self.set_wanted(index, false);
            tx.focus(KEYS[index], tx.focus_visible());
        } else if self.has_room(index) {
            self.floating = None;
            self.set_wanted(index, true);
        } else {
            self.floating_epoch = self.floating_epoch.wrapping_add(1);
            self.floating = Some(index);
            tx.focus_when_shown(KEYS[index], tx.focus_visible());
        }
        self.dock_floating();
        tx.instant();
    }

    fn dock_floating(&mut self) {
        if let Some(index) = self.floating.filter(|&i| self.has_room(i)) {
            self.set_wanted(index, true);
            self.floating = None;
        }
    }

    pub fn close_floating(&mut self, tx: &mut Tx) -> bool {
        let Some(index) = self.floating.take() else {
            return false;
        };
        tx.focus_when_shown(KEYS[index], tx.focus_visible());
        tx.instant();
        true
    }

    pub fn floating_sessions(&self) -> Option<u64> {
        (self.floating == Some(0)).then_some(self.floating_epoch)
    }
    pub fn floating_panel(&self) -> Option<u64> {
        self.floating.map(|_| self.floating_epoch)
    }
    pub fn has_floating(&self) -> bool {
        self.floating.is_some()
    }

    pub fn leave_project(&mut self) {
        self.floating = None;
        self.resizing = None;
        self.header_menu_open = false;
        self.tab_strip_menu_open = false;
        self.project_picker_open = false;
        self.pending_header_palette = false;
        self.directory_browser.dismiss();
        self.new_instance_launcher.dismiss();
        self.worktree_dialogs.dismiss();
        self.context_inspector.dismiss();
    }

    pub fn dismiss_outside(s: &mut State, tx: &mut Tx) {
        let mut changed = s.shell.floating.take().is_some();
        if std::mem::take(&mut s.shell.header_menu_open) {
            changed = true;
        }
        if std::mem::take(&mut s.shell.tab_strip_menu_open) {
            changed = true;
        }
        if std::mem::take(&mut s.shell.project_picker_open) {
            changed = true;
        }
        if s.titlebar_menu.dismiss() {
            changed = true;
        }
        if s.composer.agent_picker.take().is_some() {
            s.composer.agent_search = rune::edit::TextEdit::new("");
            changed = true;
        }
        if s.composer.thinking_picker.take().is_some() {
            changed = true;
        }
        s.composer.model_picker_active = None;
        changed |= crate::composer::view::close_model_selector(s);
        changed |= crate::git::dismiss_placement_picker(s);
        if changed {
            tx.instant();
        }
    }

    fn is_resizing(&self, index: usize) -> bool {
        self.resizing
            .is_some_and(|active| active.index == index && active.drag.is_active())
    }

    fn apply_preferred_width(&mut self, index: usize, width: f32) {
        let max = self.max_width(index);
        if width < max || self.preferred[index] <= max {
            self.preferred[index] = width.clamp(PANEL_MIN[index], max);
            self.dock_floating();
        }
    }

    fn default_width(&self, index: usize) -> f32 {
        if index == 1 && self.width > 0.0 {
            shell::default_right_panel(self.width)
        } else {
            PANEL_DEFAULT[index]
        }
    }

    fn resize(&mut self, index: usize, resize: shell::Resize, tx: &mut Tx) {
        match resize {
            shell::Resize::Start { clicks } => {
                let mut drag = shell::SplitterDrag::default();
                let current = self.panel_width(index);
                let max = self.max_width(index);
                if drag.start(current, PANEL_MIN[index], max, clicks) {
                    self.resizing = Some(ActivePanelResize {
                        index,
                        drag,
                        restore_preferred: self.preferred[index],
                    });
                } else {
                    return;
                }
            }
            shell::Resize::Move { travel, .. } => {
                let next = match self.resizing.as_mut() {
                    Some(active) if active.index == index => active.drag.move_by(travel),
                    _ => return,
                };
                if let Some(width) = next {
                    self.apply_preferred_width(index, width);
                } else {
                    tx.live_only();
                    return;
                }
            }
            shell::Resize::End { cancelled } => {
                if !self.resizing.is_some_and(|active| active.index == index) {
                    return;
                }
                if let Some(mut active) = self.resizing.take()
                    && matches!(
                        active.drag.end(cancelled),
                        Some(shell::SplitDragOutcome::Cancelled { .. })
                    )
                {
                    self.preferred[index] = active.restore_preferred;
                    self.dock_floating();
                }
            }
            shell::Resize::Set(width) => {
                self.apply_preferred_width(index, width);
            }
            shell::Resize::Reset => {
                if self.is_resizing(index) {
                    self.resizing = None;
                }
                let default = self.default_width(index);
                let max = self.max_width(index);
                self.preferred[index] = default.clamp(PANEL_MIN[index], max);
                if index == 1 {
                    self.right_width_initialized = true;
                }
                self.dock_floating();
            }
        }
        tx.instant();
    }
    fn max_width(&self, index: usize) -> f32 {
        let [left, right] = self.docked(self.wanted());
        let other = [right, left][index].unwrap_or_default();
        (self.width - CENTER_MIN - other).clamp(
            PANEL_MIN[index],
            f32::from(crate::workspace::MAX_PANEL_WIDTH),
        )
    }

    pub(super) fn wrap_floating_focus(&self, _backward: bool, tx: &mut Tx) -> bool {
        let Some(index) = self.floating else {
            return false;
        };
        if tx.focused().is_none() {
            tx.focus(KEYS[index], true);
            return true;
        }
        false
    }
}

#[cfg(target_arch = "wasm32")]
fn web_screen_portrait() -> Option<bool> {
    let window = web_sys::window()?;
    let screen = js_sys::Reflect::get(window.as_ref(), &"screen".into()).ok()?;
    let orientation = js_sys::Reflect::get(&screen, &"orientation".into()).ok()?;
    let kind = js_sys::Reflect::get(&orientation, &"type".into())
        .ok()?
        .as_string()?;
    if kind.starts_with("portrait") {
        Some(true)
    } else if kind.starts_with("landscape") {
        Some(false)
    } else {
        None
    }
}

pub fn toggle(s: &mut State, index: usize, tx: &mut Tx) {
    if s.shell.is_resizing(index) {
        s.shell.resizing = None;
    }
    s.shell.toggle(index, tx);
    let _ = s.shell.has_floating() && crate::git::dismiss_placement_picker(s);
}

pub fn view(s: &State, touch: bool, project: bool, body: El) -> El {
    let rtl = rune_theme_codenomad::catalogue::direction(strings::locale()) == "rtl";
    let docked = if project {
        s.shell.docked(s.shell.wanted())
    } else {
        [None; 2]
    };
    let floating = s.shell.floating.filter(|_| project);
    let t = strings::t;
    let inactive = |e: El| {
        if floating.is_some() {
            e.inert().a11y_hidden()
        } else {
            e
        }
    };
    let mut panel_overlays = Vec::new();
    let mut panel = |i: usize, width, is_floating| {
        let content = if i == 0 {
            sidebar::view(s, width, touch, rtl, is_floating, &mut panel_overlays)
        } else if floating != Some(0)
            && right_panel::effective_active_tab(s) == crate::workspace::RightPanelTab::Status
        {
            let (content, overlays) = status_panel::collect_overlays(&s.shell.status_hints, || {
                right_panel::view(s, width, touch, is_floating)
            });
            panel_overlays.extend(overlays);
            content
        } else {
            right_panel::view(s, width, touch, is_floating)
        };
        let pane = shell::panel(width, is_floating)
            .key(REGIONS[i])
            .role("region")
            .label(t(LABELS[i]))
            .focus_return(KEYS[i])
            .child(content);
        if is_floating {
            pane
        } else {
            let scope = s.input_scope.clone();
            pane.child(shell::panel_grip(
                if i == 0 {
                    "sessions-panel-resize"
                } else {
                    "right-panel-resize"
                },
                t(LABELS[i]),
                i == 0,
                rtl,
                s.shell.is_resizing(i),
                width,
                PANEL_MIN[i],
                s.shell.max_width(i),
                move |s: &mut State, resize, tx| {
                    if s.current_scope(&scope) {
                        let before = s.shell.preferred[i];
                        s.shell.resize(i, resize, tx);
                        if s.shell.preferred[i] != before {
                            let width = s.shell.preferred[i].round() as u16;
                            crate::workspace::panel_width(s, i, width);
                        }
                    }
                },
            ))
        }
    };
    let session = crate::launcher::pending_selection(s)
        .map(|(id, _)| id)
        .or_else(|| crate::workspace::active_session(s));
    let center_key = match session {
        Some(id) => format!("conversation-session-{id}"),
        None => "conversation-draft".into(),
    };
    let mut center = shell::conversation_column().key(center_key.clone());
    let show_header = project || !s.chat_title.is_empty() || s.files.is_some();
    let center_width = if s.shell.width > 0.0 {
        (s.shell.width - docked[0].unwrap_or(0.0) - docked[1].unwrap_or(0.0)).max(0.0)
    } else {
        0.0
    };
    let mobile_two_row = header::is_compact_mobile_at(s, center_width, touch);
    let reserve_left = project && docked[0].is_none();
    let reserve_right = project && docked[1].is_none();
    let collapsed_actions =
        header::header_actions_collapsed_at(s, center_width, reserve_left, reserve_right, touch);
    if show_header {
        center = center.child(header::header(
            s,
            project,
            docked,
            touch,
            center_width,
            mobile_two_row,
            collapsed_actions,
        ));
    } else if let Some(warning) = header::connection_warning(s) {
        center = center.child(shell::floating_notice(warning).key("connection-warning"));
    }
    let mut center = center.child(body.remaining());
    if crate::launcher::pending_selection(s).is_none()
        && (!s.messages.is_empty()
            || s.history_error
            || s.phase == crate::Phase::Failed
            || !crate::timeline::conversation_shown(s)
            || s.reader
                .as_ref()
                .is_some_and(|reader| reader.has_visible_window() || reader.has_empty_preview()))
        && let Some(drawn) = s
            .reader
            .as_ref()
            .and_then(crate::chat::reader::Reader::awaiting_first_draw)
    {
        // The layout is published by Rune after drawing; a history completion alone
        // can't start secondary reads on the same update before the frame.
        center = center.drawn_rect_into(drawn);
    }
    let mut header_overlays = Vec::new();
    header_overlays.extend(crate::git::placement_picker_open(s).then(shell::composer_overlay_host));
    if show_header {
        if collapsed_actions {
            header_menu::overlay(s, &center_key, center_width, &mut header_overlays);
        }
        let filters_anchor = if collapsed_actions {
            header_menu::TRIGGER
        } else {
            crate::settings::transcript_filters::TRIGGER
        };
        crate::settings::transcript_filters::overlay_anchored(
            s,
            &mut header_overlays,
            touch,
            center_width,
            filters_anchor,
            Some(&center_key),
        );
    }
    let mut columns = shell::columns();
    if let Some(width) = docked[0].filter(|_| floating != Some(0)) {
        columns = columns
            .child(panel(0, width, false))
            .child(rune_theme_codenomad::layout::panel_divider());
    }
    columns = columns.child(center);
    if let Some(width) = docked[1].filter(|_| floating != Some(1)) {
        columns = columns
            .child(rune_theme_codenomad::layout::panel_divider())
            .child(panel(1, width, false));
    }
    let mut root = shell::frame()
        .key("session-shell")
        .on_key_preview(super::dismiss_status_hint)
        .on_key(panel_keys);
    if project {
        for i in 0..2 {
            root = root.child(shell::toggle(
                if (i == 0) != rtl { &LEFT } else { &RIGHT },
                t(LABELS[i]),
                KEYS[i],
                i == 0,
                touch,
                s.shell.visible(i),
                crate::screen::action_tx(&s.input_scope, move |s, tx| toggle(s, i, tx)),
            ));
        }
    }
    root = root.child(inactive(columns));
    if let Some(index) = floating {
        root = root.child(panel(index, s.shell.floating_width(index), true));
    }
    header_overlays.extend(panel_overlays);
    rune_theme_codenomad::layout::with_overlays(root, header_overlays)
}

impl Panels {
    pub(crate) fn search_return_focus_key(&self, s: &State) -> &'static str {
        let project = super::shortcuts::has_project(s);
        let docked = if project {
            self.docked(self.wanted())
        } else {
            [None, None]
        };
        let center_width = if self.width > 0.0 {
            (self.width - docked[0].unwrap_or(0.0) - docked[1].unwrap_or(0.0)).max(0.0)
        } else {
            0.0
        };
        let reserve_left = project && docked[0].is_none();
        let reserve_right = project && docked[1].is_none();
        if header::header_actions_collapsed_at(
            s,
            center_width,
            reserve_left,
            reserve_right,
            layout::touch_sizes(self.touch),
        ) {
            header_menu::TRIGGER
        } else {
            "history-search-toggle"
        }
    }
}

#[cfg(test)]
mod header_right_panel_tests;
#[cfg(test)]
mod splitter_tests;
