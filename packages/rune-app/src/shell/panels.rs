mod header_menu;
pub(crate) use header_menu::TRIGGER as HEADER_MENU_TRIGGER;

use super::{connection, panel_keys, right_panel, sidebar};
use crate::{State, strings};
use rune::{El, Tx, text};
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
    pub(crate) pending_header_palette: bool,
    pub(crate) directory_browser: Box<super::directory_browser::Browser>,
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
            pending_header_palette: false,
            directory_browser: Box::default(),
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

    #[cfg(test)]
    pub(super) fn measure_with_screen(
        &mut self,
        width: f32,
        height: f32,
        touch: bool,
        screen_portrait: Option<bool>,
        tx: &mut Tx,
    ) -> Option<usize> {
        self.measure_with_screen_and_overlay(width, height, touch, screen_portrait, false, tx)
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
        self.touch = touch;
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

    fn toggle(&mut self, index: usize, tx: &mut Tx) {
        self.header_menu_open = false;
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
        self.pending_header_palette = false;
        self.directory_browser.dismiss();
        self.new_instance_launcher.dismiss();
        self.worktree_dialogs.dismiss();
    }

    pub fn dismiss_outside(s: &mut State, tx: &mut Tx) {
        let mut changed = s.shell.floating.take().is_some();
        if std::mem::take(&mut s.shell.header_menu_open) {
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
        if let Some(agent) = s.agent.as_mut()
            && agent.picker
        {
            agent.close_picker();
            changed = true;
        }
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
    let mobile_two_row = is_compact_mobile_at(s, center_width, touch);
    let reserve_left = project && docked[0].is_none();
    let reserve_right = project && docked[1].is_none();
    let collapsed_actions =
        header_actions_collapsed_at(s, center_width, reserve_left, reserve_right, touch);
    if show_header {
        center = center.child(header(
            s,
            project,
            docked,
            touch,
            center_width,
            mobile_two_row,
            collapsed_actions,
        ));
    } else if let Some(warning) = connection_warning(s) {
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
    if show_header {
        if collapsed_actions {
            header_menu::overlay(s, &center_key, &mut header_overlays);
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
    pub(crate) fn search_return_focus_key(s: &State) -> &'static str {
        let project = super::shortcuts::has_project(s);
        let docked = if project {
            s.shell.docked(s.shell.wanted())
        } else {
            [None, None]
        };
        let center_width = if s.shell.width > 0.0 {
            (s.shell.width - docked[0].unwrap_or(0.0) - docked[1].unwrap_or(0.0)).max(0.0)
        } else {
            0.0
        };
        let reserve_left = project && docked[0].is_none();
        let reserve_right = project && docked[1].is_none();
        if header_actions_collapsed_at(s, center_width, reserve_left, reserve_right, s.shell.touch)
        {
            header_menu::TRIGGER
        } else {
            "history-search-toggle"
        }
    }
}

fn is_compact_mobile_at(s: &State, center_width: f32, touch: bool) -> bool {
    (center_width > 0.0 && center_width < 480.0) || (touch && s.shell.portrait)
}

fn header_actions_collapsed_at(
    s: &State,
    center_width: f32,
    reserve_left: bool,
    reserve_right: bool,
    touch: bool,
) -> bool {
    if is_compact_mobile_at(s, center_width, touch) {
        return true;
    }
    if center_width <= 0.0 {
        return false;
    }
    let inset_w = |reserved: bool| {
        if reserved {
            if touch { 56.0 } else { 44.0 }
        } else {
            12.0
        }
    };
    let row_budget = (center_width - inset_w(reserve_left) - inset_w(reserve_right)).max(0.0);
    let threshold = if header_status_pill(s).is_some() {
        460.0
    } else {
        380.0
    };
    row_budget < threshold
}

pub(crate) fn header_mounted(s: &State) -> bool {
    s.screen.launcher().is_some_and(|l| l.project.is_some())
        || !s.chat_title.is_empty()
        || s.files.is_some()
}

fn header_status_pill(s: &State) -> Option<El> {
    if s.screen.is_launcher() {
        return None;
    }
    use rune_theme_codenomad::{
        catalogue,
        shell::notices::sidebar::{SessionBadgeKind, session_status_pill},
    };
    let render_locale = strings::locale();
    let row_status = crate::workspace::active_session(s)
        .and_then(|id| crate::workspace::session_badge_state(s, id));
    let (kind, label, tooltip): (
        SessionBadgeKind,
        std::borrow::Cow<'static, str>,
        Option<String>,
    ) = if matches!(
        row_status,
        Some(crate::workspace::SessionRowStatus::NeedsPermission)
    ) || s.agent.as_ref().is_some_and(|a| a.has_own_permissions())
    {
        (
            SessionBadgeKind::Permission,
            std::borrow::Cow::Borrowed(strings::t("sessionList.status.needsPermission")),
            None,
        )
    } else if matches!(
        row_status,
        Some(crate::workspace::SessionRowStatus::NeedsInput)
    ) || s.agent.as_ref().is_some_and(|a| a.has_own_forms())
    {
        (
            SessionBadgeKind::Permission,
            std::borrow::Cow::Borrowed(strings::t("sessionList.status.needsInput")),
            None,
        )
    } else if let Some(crate::workspace::SessionRowStatus::Retrying {
        seconds,
        attempt,
        ref message,
    }) = row_status
    {
        let text = if seconds > 0 {
            std::borrow::Cow::Owned(super::sidebar::format_retrying_in(render_locale, seconds))
        } else {
            std::borrow::Cow::Borrowed(strings::t("sessionList.status.retrying"))
        };
        let tip = (!message.is_empty() || attempt > 0).then(|| {
            catalogue::format(
                render_locale,
                "sessionList.status.retryTooltip",
                &[("message", message), ("attempt", &attempt.to_string())],
            )
        });
        (SessionBadgeKind::Retrying, text, tip)
    } else if s.phase.reconnecting() {
        (
            SessionBadgeKind::Retrying,
            std::borrow::Cow::Borrowed(strings::t("rune.reconnecting")),
            None,
        )
    } else if matches!(
        row_status,
        Some(crate::workspace::SessionRowStatus::Compacting)
    ) {
        (
            SessionBadgeKind::Compacting,
            std::borrow::Cow::Borrowed(strings::t("sessionList.status.compacting")),
            None,
        )
    } else if s.phase == crate::Phase::Streaming
        || s.agent.as_ref().is_some_and(|a| a.online && a.running)
    {
        (
            SessionBadgeKind::Working,
            std::borrow::Cow::Borrowed(strings::t("sessionList.status.working")),
            None,
        )
    } else {
        match row_status {
            Some(crate::workspace::SessionRowStatus::Working) => (
                SessionBadgeKind::Working,
                std::borrow::Cow::Borrowed(strings::t("sessionList.status.working")),
                None,
            ),
            Some(crate::workspace::SessionRowStatus::Interrupted) => (
                SessionBadgeKind::Interrupted,
                std::borrow::Cow::Borrowed(strings::t("sessionList.status.interrupted")),
                None,
            ),
            Some(crate::workspace::SessionRowStatus::Idle) => (
                SessionBadgeKind::Idle,
                std::borrow::Cow::Borrowed(strings::t("sessionList.status.idle")),
                None,
            ),
            Some(
                crate::workspace::SessionRowStatus::NeedsPermission
                | crate::workspace::SessionRowStatus::NeedsInput
                | crate::workspace::SessionRowStatus::Retrying { .. }
                | crate::workspace::SessionRowStatus::Compacting,
            )
            | None => return None,
        }
    };
    Some(session_status_pill::<State>(
        "session-header-status",
        kind,
        label.as_ref(),
        tooltip.as_deref(),
        None,
        None,
    ))
}

fn header(
    s: &State,
    project: bool,
    docked: [Option<f32>; 2],
    touch: bool,
    center_width: f32,
    mobile_two_row: bool,
    collapsed_actions: bool,
) -> El {
    let title = if let Some((_, title)) = crate::launcher::pending_selection(s) {
        title
    } else if s.chat_title.is_empty() && project {
        crate::workspace::active_project_title(s).unwrap_or_else(|| {
            s.screen
                .launcher()
                .and_then(|l| l.project.as_ref())
                .map_or("", |p| &p.path)
        })
    } else {
        &s.chat_title
    };
    let left_open = project && s.shell.visible(0);
    let active_conversation = crate::workspace::active_session(s).is_some()
        || s.agent.is_some()
        || !s.chat_title.is_empty();
    let reserve = |i: usize| project && docked[i].is_none();
    let reserve_left = reserve(0);
    let reserve_right = reserve(1);
    let inset_w = |reserved: bool| {
        if reserved {
            if touch { 56.0 } else { 44.0 }
        } else {
            12.0
        }
    };
    let row_budget = if center_width > 0.0 {
        (center_width - inset_w(reserve_left) - inset_w(reserve_right)).max(0.0)
    } else {
        0.0
    };
    let retry = connection_retry(s);

    if mobile_two_row {
        let (meter_density, show_connection_label) = if row_budget == 0.0 {
            (shell::ContextMeterDensity::DialOnly, false)
        } else if row_budget >= 310.0 && retry.is_none() {
            (shell::ContextMeterDensity::Full, true)
        } else if row_budget >= 290.0 {
            (shell::ContextMeterDensity::Compact, retry.is_none())
        } else {
            (shell::ContextMeterDensity::DialOnly, false)
        };
        let mut top_actions = Vec::with_capacity(6);
        if project || active_conversation {
            top_actions.push(context_meter(s, meter_density));
        }
        top_actions.push(shell::spacer().key("session-header-spacer-left"));
        if let Some(pill) = header_status_pill(s) {
            top_actions.push(pill);
            top_actions.push(shell::spacer().key("session-header-spacer-right"));
        }
        top_actions.push(header_menu::trigger(s, touch));
        top_actions.push(shell::connection_indicator(
            connection_dot(s),
            connection(s),
            show_connection_label,
        ));
        if let Some(retry) = retry {
            top_actions.push(retry);
        }
        let heading_text = if !title.is_empty() {
            title
        } else if project || active_conversation {
            strings::t("sessionList.session.untitled")
        } else {
            ""
        };
        let title_row = (!heading_text.is_empty()).then(|| {
            shell::header_active_title(heading_text)
                .key("chat-title")
                .role("heading")
        });
        return shell::header_two_row(reserve_left, reserve_right, touch, top_actions, title_row)
            .key("session-header");
    }

    let (meter_density, show_connection_label) = if row_budget == 0.0 {
        if touch {
            (shell::ContextMeterDensity::DialOnly, false)
        } else {
            (shell::ContextMeterDensity::Full, true)
        }
    } else if row_budget >= 410.0 && !touch {
        (shell::ContextMeterDensity::Full, true)
    } else if row_budget >= 340.0 {
        (shell::ContextMeterDensity::Full, false)
    } else if row_budget >= 290.0 {
        (shell::ContextMeterDensity::Compact, false)
    } else {
        (shell::ContextMeterDensity::DialOnly, false)
    };
    let meter = (project || active_conversation).then(|| context_meter(s, meter_density));
    let show_center_title = !left_open && !title.is_empty();
    let title_row = show_center_title.then(|| {
        shell::header_active_title(title)
            .key("chat-title")
            .role("heading")
    });
    let status_pill = header_status_pill(s);
    let mut actions = Vec::with_capacity(10);
    if let Some(meter) = meter {
        actions.push(meter);
    }
    actions.push(shell::spacer().key("session-header-spacer-left"));
    if let Some(pill) = status_pill {
        actions.push(pill);
        actions.push(shell::spacer().key("session-header-spacer-right"));
    }
    if collapsed_actions {
        actions.push(header_menu::trigger(s, touch));
    } else {
        // Mounting the inline actions removes the overflow trigger.
        actions.push(
            super::command_palette::trigger(s, touch).on_mount(|s: &mut State, tx| {
                if s.shell.header_menu_open || s.shell.pending_header_palette {
                    header_menu::close(s);
                    s.shell.pending_header_palette = false;
                    tx.instant();
                } else {
                    tx.live_only();
                }
            }),
        );
        if let Some(search) = crate::timeline::search::trigger(s) {
            actions.push(search);
        }
        if let Some(preview_btn) = crate::preview::view::header_toggle(s, touch) {
            actions.push(preview_btn);
        }
        if let Some(filters) = crate::settings::transcript_filters::trigger(s, touch) {
            actions.push(filters);
        }
        actions.push(crate::files::view::toggle(s));
    }
    actions.push(shell::connection_indicator(
        connection_dot(s),
        connection(s),
        show_connection_label,
    ));
    if let Some(retry) = retry {
        actions.push(retry);
    }
    if title_row.is_some() {
        shell::header_two_row(reserve_left, reserve_right, touch, actions, title_row)
            .key("session-header")
    } else {
        shell::header(reserve_left, reserve_right, touch, actions).key("session-header")
    }
}

pub(crate) fn context_avail_tokens(s: &State) -> Option<u64> {
    s.agent.as_ref().and_then(|agent| {
        let current = agent.current.as_ref()?;
        let provider = current["providerID"].as_str();
        let id = current["id"].as_str();
        let variant = current["variant"].as_str();
        let from_catalog = provider.zip(id).and_then(|(provider, id)| {
            let exact = agent.models.iter().find(|model| {
                model.reference["providerID"].as_str() == Some(provider)
                    && model.reference["id"].as_str() == Some(id)
                    && model.reference["variant"].as_str() == variant
            });
            exact
                .or_else(|| {
                    agent.models.iter().find(|model| {
                        model.reference["providerID"].as_str() == Some(provider)
                            && model.reference["id"].as_str() == Some(id)
                            && model.reference.get("variant").is_none()
                    })
                })
                .and_then(|model| model.limit.and_then(|limit| limit.available()))
        });
        from_catalog.or_else(|| {
            current["limit"]["input"]
                .as_u64()
                .filter(|limit| *limit > 0)
                .or_else(|| {
                    current["limit"]["context"]
                        .as_u64()
                        .filter(|limit| *limit > 0)
                })
        })
    })
}

fn context_meter(s: &State, density: shell::ContextMeterDensity) -> El {
    let (used, avail) = if s.screen.is_launcher() {
        (0, None)
    } else {
        let used = s
            .messages
            .iter()
            .rev()
            .filter(|row| row.role == "assistant")
            .filter_map(|row| row.usage)
            .map(|u| {
                u.input
                    .saturating_add(u.cache_read)
                    .saturating_add(u.cache_write)
                    .saturating_add(u.output)
                    .saturating_add(u.reasoning)
            })
            .find(|&tokens| tokens > 0)
            .unwrap_or(0);
        let avail = context_avail_tokens(s).or_else(|| {
            s.reader
                .as_ref()
                .and_then(|reader| reader.cached_context_avail)
        });
        (used, avail)
    };
    let locale = strings::locale();
    let used_label = strings::t("instanceShell.metrics.usedLabel");
    let avail_label = strings::t("instanceShell.metrics.availableLabel");
    let used_compact = rune_theme_codenomad::usage::numbers::compact(locale, used);
    let used_exact = rune_theme_codenomad::usage::numbers::exact(locale, used);
    let (avail_compact, avail_exact) = match avail {
        Some(limit) => (
            rune_theme_codenomad::usage::numbers::compact(locale, limit),
            rune_theme_codenomad::usage::numbers::exact(locale, limit),
        ),
        None => ("--".to_owned(), "--".to_owned()),
    };
    let ratio = avail.map(|limit| (used as f32 / limit.max(1) as f32).min(1.0));
    let tooltip = match ratio {
        Some(value) => format!(
            "{used_label}: {used_exact} / {avail_label}: {avail_exact} ({}%)",
            (value * 100.0).round() as u32
        ),
        None => format!("{used_label}: {used_exact} / {avail_label}: {avail_exact}"),
    };
    shell::context_meter(
        used_label,
        &used_compact,
        avail_label,
        &avail_compact,
        ratio,
        density,
        &tooltip,
    )
}

fn connection_dot(s: &State) -> shell::ServiceDot {
    match s.phase {
        crate::Phase::Loading if s.loading_from_connected_workspace && !s.stream_offline => {
            shell::ServiceDot::Ready
        }
        crate::Phase::Ready | crate::Phase::Streaming => shell::ServiceDot::Ready,
        crate::Phase::Loading
        | crate::Phase::Reconnecting
        | crate::Phase::StreamDisconnected { .. } => shell::ServiceDot::Pending,
        crate::Phase::Failed => shell::ServiceDot::Error,
        #[cfg(target_arch = "wasm32")]
        crate::Phase::WorkspaceMissing => shell::ServiceDot::Pending,
        #[cfg(target_arch = "wasm32")]
        crate::Phase::RestoreFailed => shell::ServiceDot::Error,
    }
}

fn connection_retry(s: &State) -> Option<El> {
    let failed = s.phase == crate::Phase::Failed;
    #[cfg(target_arch = "wasm32")]
    let failed = failed || s.phase == crate::Phase::RestoreFailed;
    failed.then(|| {
        layout::button_tx(
            strings::t("sessionList.loadError.retry"),
            false,
            crate::screen::action_tx(&s.input_scope, crate::retry_connection),
        )
        .key("connection-retry")
    })
}

fn connection_warning(s: &State) -> Option<El> {
    #[cfg(target_arch = "wasm32")]
    if s.phase == crate::Phase::WorkspaceMissing {
        return Some(text(connection(s)).role("status"));
    }
    match &s.phase {
        phase if phase.reconnecting() => Some(text(connection(s)).role("status")),
        _ => connection_retry(s),
    }
}

#[cfg(test)]
mod header_right_panel_tests;
#[cfg(test)]
mod splitter_tests;
