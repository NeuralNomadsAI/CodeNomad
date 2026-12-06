//! Right-panel customization: tab and Status section order/visibility,
//! drag-reorder and keyboard-reorder state, Solid-compatible JSON persistence, and popover view.

use crate::{State, backend::Backend, platform, strings::t, workspace::RightPanelTab};
use codenomad_client::{
    Receiver, TryRecvError, bounded,
    plugins::{self, ActionError, ActivationResult, MISSIONS_PLUGIN_ID, Scope},
};
use rune::{El, Tx, col, text};
use rune_theme_codenomad::{
    Space, TextRole, catalogue,
    layout::{self, Layout},
    settings as chrome, status_panel,
    toggle_sweep::{Sweep, Timing},
};
use std::{collections::HashSet, rc::Rc, sync::Mutex};

#[cfg(any(target_arch = "wasm32", not(test)))]
pub(crate) const STORAGE_KEY: &str = "opencode-session-right-panel-customization-v1";
pub(crate) const SECTION_GOAL: &str = "goal";
pub(crate) const SECTION_AUTOMATIONS: &str = "automations";
pub(crate) const SECTION_TOKENS: &str = "tokens";
pub(crate) const SECTION_PERMISSIONS: &str = "permissions";
pub(crate) const SECTION_PROVIDER_USAGE: &str = "provider-usage";
pub(crate) const SECTION_BACKGROUND_PROCESSES: &str = "background-processes";
pub(crate) const SECTION_MCP: &str = "mcp";
pub(crate) const SECTION_PLUGINS: &str = "plugins";

pub(crate) const CORE_STATUS_SECTION_IDS: [&str; 8] = [
    SECTION_GOAL,
    SECTION_AUTOMATIONS,
    SECTION_TOKENS,
    SECTION_PERMISSIONS,
    SECTION_PROVIDER_USAGE,
    SECTION_BACKGROUND_PROCESSES,
    SECTION_MCP,
    SECTION_PLUGINS,
];

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct RightPanelCustomization {
    pub tab_order: Vec<String>,
    pub hidden_tab_ids: Vec<String>,
    pub status_section_order: Vec<String>,
    pub hidden_status_section_ids: Vec<String>,
}

impl RightPanelCustomization {
    #[cfg(any(test, target_arch = "wasm32"))]
    pub(crate) fn parse(raw: &str) -> Self {
        let Ok(parsed) = serde_json::from_str::<serde_json::Value>(raw) else {
            return Self::default();
        };
        Self::from_json(&parsed)
    }

    pub(crate) fn from_json(value: &serde_json::Value) -> Self {
        Self {
            tab_order: read_string_array(value.get("tabOrder")),
            hidden_tab_ids: read_string_array(value.get("hiddenTabIds")),
            status_section_order: read_status_section_ids(value.get("statusSectionOrder")),
            hidden_status_section_ids: read_status_section_ids(value.get("hiddenStatusSectionIds")),
        }
    }

    /// Parses Solid's `layout["opencode-session-right-panel-customization-v1"]` entry,
    /// which Solid stores as a JSON-encoded string (`JSON.stringify(next)`), or as a JSON object.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn from_layout_value(value: &serde_json::Value) -> Option<Self> {
        match value {
            serde_json::Value::String(raw) => serde_json::from_str::<serde_json::Value>(raw)
                .ok()
                .filter(serde_json::Value::is_object)
                .map(|parsed| Self::from_json(&parsed)),
            serde_json::Value::Object(_) => Some(Self::from_json(value)),
            _ => None,
        }
    }

    #[cfg(any(target_arch = "wasm32", not(test)))]
    pub(crate) fn to_json_string(&self) -> Option<String> {
        serde_json::to_string(&serde_json::json!({
            "tabOrder": self.tab_order,
            "hiddenTabIds": self.hidden_tab_ids,
            "statusSectionOrder": self.status_section_order,
            "hiddenStatusSectionIds": self.hidden_status_section_ids,
        }))
        .ok()
    }

    pub(crate) fn ordered_all_tabs(&self, available: &[RightPanelTab]) -> Vec<RightPanelTab> {
        sort_by_order(available, &self.tab_order, tab_id)
    }

    pub(crate) fn ordered_visible_tabs(&self, available: &[RightPanelTab]) -> Vec<RightPanelTab> {
        let sorted = self.ordered_all_tabs(available);
        let hidden: HashSet<&str> = self.hidden_tab_ids.iter().map(String::as_str).collect();
        let visible: Vec<RightPanelTab> = sorted
            .iter()
            .copied()
            .filter(|tab| *tab == RightPanelTab::Status || !hidden.contains(tab_id(*tab)))
            .collect();
        if visible.is_empty() {
            sorted.into_iter().take(1).collect()
        } else {
            visible
        }
    }

    pub(crate) fn ordered_all_sections(&self, available: &[&'static str]) -> Vec<&'static str> {
        sort_by_order(available, &self.status_section_order, |id| id)
    }

    pub(crate) fn ordered_visible_sections(&self, available: &[&'static str]) -> Vec<&'static str> {
        let sorted = self.ordered_all_sections(available);
        let hidden: HashSet<&str> = self
            .hidden_status_section_ids
            .iter()
            .map(String::as_str)
            .collect();
        let visible: Vec<&'static str> = sorted
            .iter()
            .copied()
            .filter(|id| !hidden.contains(*id))
            .collect();
        if visible.is_empty() {
            sorted.into_iter().take(1).collect()
        } else {
            visible
        }
    }

    pub(crate) fn is_tab_hidden(&self, id: &str) -> bool {
        id != "status" && self.hidden_tab_ids.iter().any(|entry| entry == id)
    }

    pub(crate) fn is_section_hidden(&self, id: &str) -> bool {
        self.hidden_status_section_ids
            .iter()
            .any(|entry| entry == id)
    }

    pub(crate) fn set_tab_hidden(&mut self, id: &str, hidden: bool) -> bool {
        if id == "status" {
            return false;
        }
        set_hidden(&mut self.hidden_tab_ids, id, hidden)
    }

    pub(crate) fn set_section_hidden(
        &mut self,
        available: &[&'static str],
        id: &str,
        hidden: bool,
    ) -> bool {
        if hidden {
            let visible = self.ordered_visible_sections(available);
            if visible.len() <= 1 && visible.contains(&id) {
                return false;
            }
        }
        set_hidden(&mut self.hidden_status_section_ids, id, hidden)
    }

    pub(crate) fn reorder_tab(
        &mut self,
        displayed: &[&str],
        source_id: &str,
        target_id: &str,
        after: bool,
    ) -> bool {
        let next = reorder_items_at(&self.tab_order, displayed, source_id, target_id, after);
        if next == self.tab_order {
            return false;
        }
        self.tab_order = next;
        true
    }

    pub(crate) fn move_tab(&mut self, displayed: &[&str], id: &str, delta: i8) -> bool {
        let Some(index) = displayed.iter().position(|entry| *entry == id) else {
            return false;
        };
        let target_index = if delta < 0 {
            index.checked_sub(1)
        } else {
            (index + 1 < displayed.len()).then_some(index + 1)
        };
        let Some(target) = target_index.and_then(|idx| displayed.get(idx)).copied() else {
            return false;
        };
        self.reorder_tab(displayed, id, target, delta > 0)
    }

    pub(crate) fn order_tab_entries<T>(&self, entries: Vec<(String, T)>) -> Vec<(String, T)> {
        if self.tab_order.is_empty()
            || !entries
                .iter()
                .any(|(id, _)| self.tab_order.iter().any(|saved| saved == id))
        {
            return entries;
        }
        let mut ranked: Vec<(usize, (String, T))> = Vec::new();
        let mut unranked: Vec<(String, T)> = Vec::new();
        for entry in entries {
            if let Some(pos) = self.tab_order.iter().position(|saved| saved == &entry.0) {
                ranked.push((pos, entry));
            } else {
                unranked.push(entry);
            }
        }
        ranked.sort_by_key(|(pos, _)| *pos);
        let mut result: Vec<(String, T)> = ranked.into_iter().map(|(_, entry)| entry).collect();
        result.extend(unranked);
        result
    }

    pub(crate) fn reorder_status_section(
        &mut self,
        displayed: &[&str],
        source_id: &str,
        target_id: &str,
    ) -> bool {
        let next = reorder_items(&self.status_section_order, displayed, source_id, target_id);
        if next == self.status_section_order {
            return false;
        }
        self.status_section_order = next;
        true
    }

    pub(crate) fn move_status_section(&mut self, displayed: &[&str], id: &str, delta: i8) -> bool {
        let Some(index) = displayed.iter().position(|entry| *entry == id) else {
            return false;
        };
        let target_index = if delta < 0 {
            index.checked_sub(1)
        } else {
            (index + 1 < displayed.len()).then_some(index + 1)
        };
        let Some(target) = target_index.and_then(|idx| displayed.get(idx)).copied() else {
            return false;
        };
        self.reorder_status_section(displayed, id, target)
    }
}

#[cfg(not(test))]
static GLOBAL_CONFIG: Mutex<Option<RightPanelCustomization>> = Mutex::new(None);

#[cfg(test)]
static TEST_CONFIGS: Mutex<
    Option<std::collections::HashMap<std::thread::ThreadId, RightPanelCustomization>>,
> = Mutex::new(None);

fn with_global_config<R>(f: impl FnOnce(&mut RightPanelCustomization) -> R) -> R {
    #[cfg(not(test))]
    {
        let mut slot = GLOBAL_CONFIG
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let cfg = slot.get_or_insert_with(load_persisted);
        f(cfg)
    }
    #[cfg(test)]
    {
        let mut map = TEST_CONFIGS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let entry = map
            .get_or_insert_with(std::collections::HashMap::new)
            .entry(std::thread::current().id())
            .or_insert_with(load_persisted);
        f(entry)
    }
}

pub(crate) fn current() -> RightPanelCustomization {
    with_global_config(|cfg| cfg.clone())
}

pub(crate) fn mutate(f: impl FnOnce(&mut RightPanelCustomization) -> bool) -> bool {
    let next = with_global_config(|cfg| f(cfg).then(|| cfg.clone()));
    if let Some(cfg) = next {
        save_persisted(&cfg);
        true
    } else {
        false
    }
}

pub(crate) fn reset() {
    let next = RightPanelCustomization::default();
    with_global_config(|cfg| {
        *cfg = next.clone();
    });
    save_persisted(&next);
}

#[cfg(test)]
pub(crate) fn set_for_test(config: RightPanelCustomization) {
    with_global_config(|cfg| {
        *cfg = config;
    });
}

struct MissionsActivationFlight {
    backend: Backend,
    enabled: bool,
    rx: Receiver<Result<ActivationResult, ActionError>>,
}

pub(crate) struct CustomizationState {
    pub(crate) popover_open: bool,
    pub(crate) status_group_expanded: bool,
    pub(crate) dragging_section: Option<&'static str>,
    pub(crate) dragging_section_preview: Option<(Option<f32>, f32)>,
    pub(crate) dragging_section_pointer: Option<[f32; 2]>,
    pub(crate) tab_strip: rune_theme_codenomad::tabs::scroll::TabStripState,
    pub(crate) confirm_disable_missions: bool,
    missions_activation: Option<MissionsActivationFlight>,
    queued_missions_activation: Option<(Backend, String, bool)>,
    sweep: Sweep<Visibility>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Visibility {
    Tab(RightPanelTab),
    Section(&'static str),
}

impl Default for CustomizationState {
    fn default() -> Self {
        Self {
            popover_open: false,
            status_group_expanded: true,
            dragging_section: None,
            dragging_section_preview: None,
            dragging_section_pointer: None,
            tab_strip: rune_theme_codenomad::tabs::scroll::TabStripState::with_scroll_key(
                "right-panel-tabs-scroll",
            ),
            confirm_disable_missions: false,
            missions_activation: None,
            queued_missions_activation: None,
            sweep: Sweep::default(),
        }
    }
}

impl CustomizationState {
    pub(super) fn reset_for_scope_change(&mut self) {
        self.confirm_disable_missions = false;
        self.missions_activation = None;
        self.queued_missions_activation = None;
        self.dragging_section = None;
        self.dragging_section_preview = None;
        self.dragging_section_pointer = None;
        self.tab_strip.cancel_drag();
    }

    pub(crate) fn handle_section_drag(
        &mut self,
        section_id: &'static str,
        displayed: &[&str],
        drag: status_panel::SectionDrag,
    ) {
        match drag {
            status_panel::SectionDrag::Start => {
                self.dragging_section = Some(section_id);
                self.dragging_section_preview = None;
                self.dragging_section_pointer = None;
            }
            status_panel::SectionDrag::Move {
                indicator_y,
                ghost_y,
                pointer,
            } => {
                if self.dragging_section == Some(section_id) {
                    self.dragging_section_preview = Some((indicator_y, ghost_y));
                    self.dragging_section_pointer = Some(pointer);
                }
            }
            status_panel::SectionDrag::Step(dir) => {
                mutate(|cfg| cfg.move_status_section(displayed, section_id, dir));
            }
            status_panel::SectionDrag::End => {
                self.dragging_section = None;
                self.dragging_section_preview = None;
                self.dragging_section_pointer = None;
            }
        }
    }
}

pub(crate) fn tab_id(tab: RightPanelTab) -> &'static str {
    match tab {
        RightPanelTab::Status => "status",
        RightPanelTab::Files => "files",
        RightPanelTab::Missions => "missions",
    }
}

pub(crate) fn tab_label(tab: RightPanelTab) -> &'static str {
    t(match tab {
        RightPanelTab::Status => "instanceShell.rightPanel.tabs.status",
        RightPanelTab::Files => "instanceShell.rightPanel.tabs.files",
        RightPanelTab::Missions => "instanceShell.rightPanel.tabs.missions",
    })
}

pub(crate) fn section_label(id: &str) -> &'static str {
    t(match id {
        SECTION_GOAL => "instanceShell.goal.label",
        SECTION_AUTOMATIONS => "instanceShell.automations.label",
        SECTION_TOKENS => "instanceShell.rightPanel.sections.tokens",
        SECTION_PERMISSIONS => "permissions.title",
        SECTION_PROVIDER_USAGE => "providerUsage.title",
        SECTION_BACKGROUND_PROCESSES => "instanceShell.rightPanel.sections.backgroundProcesses",
        SECTION_MCP => "instanceShell.rightPanel.sections.mcp",
        SECTION_PLUGINS => "instanceShell.rightPanel.sections.plugins",
        _ => "instanceShell.rightPanel.tabs.status",
    })
}

fn missions_activation_target(s: &State) -> Option<(Backend, String)> {
    let (backend, panel_dir) = match s.status_services.plugins.active_target() {
        Some((backend, dir)) => (backend.clone(), dir),
        None => (s.screen.launcher().and_then(|l| l.project_backend())?, None),
    };
    if !codenomad_client::history::valid_id(&backend.workspace) {
        return None;
    }
    let directory = panel_dir
        .or_else(|| {
            s.screen
                .launcher()
                .and_then(|l| l.project.as_ref())
                .filter(|p| p.id == backend.workspace)
                .map(|p| p.path.as_str())
        })
        .or_else(|| crate::workspace::active_workspace(s).map(|(_, w)| w.folder.as_str()))
        .filter(|dir| codenomad_client::absolute_server_path(dir))?
        .to_owned();
    Some((backend, directory))
}

fn same_missions_target(s: &State, backend: &Backend) -> bool {
    let current = s
        .status_services
        .plugins
        .active_target()
        .map(|(b, _)| b.clone())
        .or_else(|| s.screen.launcher().and_then(|l| l.project_backend()));
    current.is_some_and(|current_backend| {
        current_backend.base == backend.base
            && current_backend.workspace == backend.workspace
            && current_backend.client.same_connection(&backend.client)
    })
}

fn start_missions_activation(s: &mut State, backend: Backend, directory: String, enabled: bool) {
    let (tx, rx) = bounded(1);
    let wake = s.wake.clone();
    let req_backend = backend.clone();
    s.status_services.customize.missions_activation = Some(MissionsActivationFlight {
        backend,
        enabled,
        rx,
    });
    platform::spawn(async move {
        let outcome = plugins::set_activation(
            &req_backend,
            &directory,
            MISSIONS_PLUGIN_ID,
            Scope::Global,
            enabled,
            true,
        )
        .await;
        let _ = tx.send(outcome).await;
        wake();
    });
}

fn dispatch_missions_activation(s: &mut State, enabled: bool) {
    let Some((backend, directory)) = missions_activation_target(s) else {
        return;
    };
    if s.status_services.customize.missions_activation.is_some() {
        s.status_services.customize.queued_missions_activation =
            Some((backend, directory, enabled));
    } else {
        start_missions_activation(s, backend, directory, enabled);
    }
}

fn missions_save_error_message() -> String {
    catalogue::format(
        crate::strings::locale(),
        "instanceServiceStatus.plugins.errors.save",
        &[
            ("name", t("instanceShell.rightPanel.tabs.missions")),
            ("scope", t("instanceServiceStatus.plugins.scope.global")),
        ],
    )
}

pub(super) fn poll(s: &mut State) -> bool {
    let outcome = match s.status_services.customize.missions_activation.as_ref() {
        Some(flight) => match flight.rx.try_recv() {
            Ok(outcome) => Some(outcome),
            Err(TryRecvError::Closed) => Some(Err(ActionError::Failed)),
            Err(TryRecvError::Empty) => None,
        },
        None => None,
    };
    let Some(outcome) = outcome else {
        return false;
    };
    let flight = s
        .status_services
        .customize
        .missions_activation
        .take()
        .unwrap();
    if same_missions_target(s, &flight.backend) {
        if outcome.is_err() {
            super::notifications::emit_from(
                s,
                flight.backend.clone(),
                super::notifications::Category::Opencode,
                missions_save_error_message(),
                true,
            );
        }
        s.status_services.plugins.apply_missions_activation(
            &flight.backend,
            flight.enabled,
            outcome,
        );
    }
    if let Some((q_backend, q_dir, q_enabled)) = s
        .status_services
        .customize
        .queued_missions_activation
        .take()
        && same_missions_target(s, &q_backend)
    {
        start_missions_activation(s, q_backend, q_dir, q_enabled);
    }
    true
}

pub(super) fn popover_view(
    s: &State,
    panel_width: f32,
    touch: bool,
    available_tabs: &[RightPanelTab],
    available_sections: &[&'static str],
) -> Option<El> {
    let state = &s.status_services.customize;
    if !state.popover_open {
        return None;
    }

    let config = current();
    enum CustomizeTab {
        Core(RightPanelTab),
        #[cfg(not(target_arch = "wasm32"))]
        Script(codenomad_client::panel_scripts::Package),
    }
    let raw_tab_entries: Vec<(String, CustomizeTab)> = {
        let core = available_tabs
            .iter()
            .copied()
            .map(|tab| (tab_id(tab).to_owned(), CustomizeTab::Core(tab)));
        #[cfg(not(target_arch = "wasm32"))]
        {
            core.chain(
                s.panel_scripts
                    .installed()
                    .iter()
                    .cloned()
                    .map(|pkg| (pkg.id.clone(), CustomizeTab::Script(pkg))),
            )
            .collect()
        }
        #[cfg(target_arch = "wasm32")]
        {
            core.collect()
        }
    };
    let ordered_tab_entries = config.order_tab_entries(raw_tab_entries);
    let displayed_tab_ids: Vec<String> = ordered_tab_entries
        .iter()
        .map(|(id, _)| id.clone())
        .collect();
    let ordered_sections = config.ordered_all_sections(available_sections);
    let visible_sections = config.ordered_visible_sections(available_sections);
    let visible_section_count = visible_sections.len();

    let available: Rc<[_]> = Rc::from(available_sections);
    let scope = s.input_scope.clone();
    let set_visibility = move |s: &mut State, choices: Vec<Visibility>, on: bool, tx: &mut Tx| {
        if !s.current_scope(&scope) || !s.status_services.customize.popover_open {
            return;
        }
        let current_tab = crate::workspace::right_panel_tab(s);
        let hide_current = !on && choices.contains(&Visibility::Tab(current_tab));
        if mutate(|cfg| {
            let mut changed = false;
            for choice in choices {
                changed |= match choice {
                    Visibility::Tab(tab) => cfg.set_tab_hidden(tab_id(tab), !on),
                    Visibility::Section(id) => cfg.set_section_hidden(&available, id, !on),
                };
            }
            changed
        }) {
            if hide_current {
                crate::workspace::set_right_panel_tab(s, RightPanelTab::Status);
            }
            tx.instant();
        }
    };
    let decorate = |button, choice, visible: bool, skip| {
        if touch || skip {
            button
        } else {
            let toggle = set_visibility.clone();
            state.sweep.control(
                button,
                "right-panel-customization",
                choice,
                visible,
                Timing::Live,
                move |s, tx| toggle(s, vec![choice], !visible, tx),
                set_visibility.clone(),
            )
        }
    };
    let make_tab_move = |id: String, scroll_key: String| -> Option<status_panel::Move<State>> {
        if displayed_tab_ids.len() <= 1 {
            return None;
        }
        let scope_move = s.input_scope.clone();
        let all_ids = displayed_tab_ids.clone();
        Some(Rc::new(move |s: &mut State, step: i8, tx: &mut Tx| {
            if s.current_scope(&scope_move) {
                let refs: Vec<&str> = all_ids.iter().map(String::as_str).collect();
                if mutate(|cfg| cfg.move_tab(&refs, &id, step)) {
                    tx.scroll_into_view_in("right-panel-customization-popover", scroll_key.clone());
                    tx.instant();
                }
            }
        }))
    };
    let mut rows = Vec::new();
    for (entry_id, entry) in ordered_tab_entries {
        match entry {
            CustomizeTab::Core(RightPanelTab::Status) => {
                let scope = s.input_scope.clone();
                rows.push(status_panel::customization_status_parent_row_movable(
                    tab_label(RightPanelTab::Status),
                    state.status_group_expanded,
                    move |s: &mut State, _tx| {
                        if s.current_scope(&scope) {
                            s.status_services.customize.status_group_expanded =
                                !s.status_services.customize.status_group_expanded;
                        }
                    },
                    make_tab_move(entry_id, "right-panel-customize-status-group".to_owned()),
                ));
                if state.status_group_expanded {
                    let displayed: Vec<&'static str> = ordered_sections.clone();
                    for section_id in displayed.iter().copied() {
                        let visible = !config.is_section_hidden(section_id);
                        let disable_hide = visible && visible_section_count <= 1;
                        let label = section_label(section_id);
                        let toggle = set_visibility.clone();
                        let choice = Visibility::Section(section_id);
                        let scope_move = s.input_scope.clone();
                        let moved = displayed.clone();
                        let section_row_key = format!("customize-section-{section_id}");
                        let on_move: status_panel::Move<State> = Rc::new(move |s, step, tx| {
                            if s.current_scope(&scope_move)
                                && mutate(|cfg| cfg.move_status_section(&moved, section_id, step))
                            {
                                tx.scroll_into_view_in(
                                    "right-panel-customization-popover",
                                    section_row_key.clone(),
                                );
                                tx.instant();
                            }
                        });

                        let button = status_panel::customization_item_row(
                            format!("customize-section-{section_id}"),
                            label,
                            visible,
                            disable_hide,
                            false,
                            true,
                            move |s: &mut State, tx| {
                                toggle(s, vec![choice], !visible, tx);
                            },
                            Some(on_move),
                        );
                        rows.push(decorate(button, choice, visible, disable_hide));
                    }
                }
            }
            CustomizeTab::Core(tab) => {
                let id = tab_id(tab);
                let visible = !config.is_tab_hidden(id);
                let choice = Visibility::Tab(tab);
                let toggle = set_visibility.clone();
                let toggle_scope = s.input_scope.clone();
                let button = status_panel::customization_item_row(
                    format!("customize-tab-{id}"),
                    tab_label(tab),
                    visible,
                    false,
                    false,
                    false,
                    move |s: &mut State, tx| {
                        if tab == RightPanelTab::Missions && visible {
                            if s.current_scope(&toggle_scope)
                                && s.status_services.customize.popover_open
                            {
                                s.status_services.customize.confirm_disable_missions = true;
                                tx.instant();
                            }
                        } else if tab == RightPanelTab::Missions {
                            if s.current_scope(&toggle_scope)
                                && s.status_services.customize.popover_open
                            {
                                s.status_services.customize.confirm_disable_missions = false;
                                toggle(s, vec![choice], true, tx);
                                dispatch_missions_activation(s, true);
                            }
                        } else {
                            toggle(s, vec![choice], !visible, tx);
                        }
                    },
                    make_tab_move(entry_id, format!("customize-tab-{id}")),
                );
                rows.push(decorate(
                    button,
                    choice,
                    visible,
                    tab == RightPanelTab::Missions,
                ));
                if tab == RightPanelTab::Missions && visible && state.confirm_disable_missions {
                    let title = t("alertDialog.fallbackTitle.warning");
                    let message = t("missions.activation.disableConfirm");
                    let confirm_toggle = set_visibility.clone();
                    let confirm_scope = s.input_scope.clone();
                    let cancel_scope = s.input_scope.clone();
                    let modal_scope = s.input_scope.clone();
                    rows.push(
                        col()
                            .key("customize-missions-disable-confirm-dialog")
                            .full_width()
                            .inset_surface()
                            .pad(Space::Sm)
                            .separate(Space::Xs)
                            .role("alertdialog")
                            .label(title)
                            .description(message)
                            .focus_return("customize-tab-missions")
                            .modal_tx(true, move |s: &mut State, tx| {
                                if s.current_scope(&modal_scope) {
                                    s.status_services.customize.confirm_disable_missions = false;
                                    tx.return_focus("customize-tab-missions", tx.focus_visible());
                                    tx.instant();
                                }
                            })
                            .child(text(title).text_role(TextRole::Button).role("heading"))
                            .child(text(message).text_role(TextRole::Small).wrap())
                            .child(
                                layout::action_row()
                                    .child(
                                        chrome::secondary_action_tx(
                                            t("alertDialog.actions.cancel"),
                                            false,
                                            move |s: &mut State, tx| {
                                                if s.current_scope(&cancel_scope) {
                                                    s.status_services
                                                        .customize
                                                        .confirm_disable_missions = false;
                                                    tx.return_focus(
                                                        "customize-tab-missions",
                                                        tx.focus_visible(),
                                                    );
                                                    tx.instant();
                                                }
                                            },
                                        )
                                        .key("customize-missions-disable-cancel")
                                        .autofocus(),
                                    )
                                    .child(
                                        chrome::primary_action_tx(
                                            t("alertDialog.actions.confirm"),
                                            false,
                                            move |s: &mut State, tx| {
                                                if s.current_scope(&confirm_scope)
                                                    && s.status_services.customize.popover_open
                                                {
                                                    s.status_services
                                                        .customize
                                                        .confirm_disable_missions = false;
                                                    confirm_toggle(
                                                        s,
                                                        vec![Visibility::Tab(
                                                            RightPanelTab::Missions,
                                                        )],
                                                        false,
                                                        tx,
                                                    );
                                                    dispatch_missions_activation(s, false);
                                                    tx.return_focus(
                                                        "customize-tab-missions",
                                                        tx.focus_visible(),
                                                    );
                                                }
                                            },
                                        )
                                        .key("customize-missions-disable-confirm"),
                                    ),
                            ),
                    );
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            CustomizeTab::Script(package) => {
                let host = &s.panel_scripts;
                let (key, name, enabled) = (
                    format!("customize-tab-extension-{}", package.id),
                    package.name.clone(),
                    package.enabled,
                );
                let toggle = scoped(s, move |s, wake| {
                    s.panel_scripts.set_enabled(&package, !enabled, wake)
                });
                rows.push(status_panel::customization_item_row(
                    key.clone(),
                    &name,
                    enabled,
                    !host.can_review(),
                    false,
                    false,
                    move |s: &mut State, tx| toggle(s, tx),
                    make_tab_move(entry_id, key),
                ));
            }
        }
    }

    let extensions = extension_section(s);

    let scope_reset = s.input_scope.clone();
    let scope_dismiss = s.input_scope.clone();
    Some(status_panel::customization_popover(
        t("instanceShell.rightPanel.customize.title"),
        panel_width,
        rows,
        t("instanceShell.rightPanel.customize.reset"),
        move |s: &mut State, tx| {
            if s.current_scope(&scope_reset) {
                s.status_services.customize.confirm_disable_missions = false;
                reset();
                tx.instant();
            }
        },
        move |s: &mut State, tx| {
            if s.current_scope(&scope_dismiss) {
                s.status_services.customize.popover_open = false;
                s.status_services.customize.confirm_disable_missions = false;
                s.panel_scripts.forget_pending();
                tx.return_focus("right-panel-customize-toggle", tx.focus_visible());
            }
        },
        extensions,
    ))
}

/// A handler of the Extensions section: it acts only while its window scope is current.
fn scoped(
    s: &State,
    act: impl Fn(&mut State, &codenomad_client::Wake) + 'static,
) -> Rc<dyn Fn(&mut State, &mut Tx)> {
    scoped_with(s, true, act)
}

/// Same scoped Extensions handler without `tx.instant()` so disclosure chevrons rotate smoothly
/// while the popover's `.instant_changes()` snaps its layout.
fn scoped_disclosure(
    s: &State,
    act: impl Fn(&mut State, &codenomad_client::Wake) + 'static,
) -> Rc<dyn Fn(&mut State, &mut Tx)> {
    scoped_with(s, false, act)
}

fn scoped_with(
    s: &State,
    instant: bool,
    act: impl Fn(&mut State, &codenomad_client::Wake) + 'static,
) -> Rc<dyn Fn(&mut State, &mut Tx)> {
    let scope = s.input_scope.clone();
    Rc::new(move |s, tx| {
        if s.current_scope(&scope) && s.status_services.customize.popover_open {
            let wake = s.wake.clone();
            act(s, &wake);
            if instant {
                tx.instant();
            }
        }
    })
}

/// The Extensions section under Reset: the search field, then the installed panel scripts and
/// the catalogue's other ones, or the review of the package about to be installed.
fn extension_section(s: &State) -> Vec<El> {
    use crate::panel_scripts::Catalogue;
    let host = &s.panel_scripts;
    let open = scoped_disclosure(s, |s, wake| s.panel_scripts.open_section(wake));
    let mut out = vec![
        status_panel::customization_divider(),
        status_panel::customization_disclosure(
            t("panelExtensions.section"),
            host.section_open,
            move |s: &mut State, tx| open(s, tx),
        ),
    ];
    // Shown with the section closed too: a tab's checkbox above may be what failed.
    if let Some(error) = host.error() {
        out.push(status_panel::extension_note(
            "panel-extension-error",
            t(error),
            true,
        ));
    }
    if !host.section_open {
        return out;
    }
    let busy = !host.can_review();
    if let Some(package) = &host.reviewed {
        let permissions: Vec<String> = package
            .permissions
            .iter()
            // Every package reads the session context: the heading says so, no line repeats it.
            .filter(|name| *name != "session.context")
            .filter_map(|name| {
                rune_theme_codenomad::catalogue::message(
                    crate::strings::locale(),
                    &format!("panelExtensions.api4.{name}"),
                )
                .map(str::to_owned)
            })
            .collect();
        let trust = scoped(s, |s, _| s.panel_scripts.trusted = !s.panel_scripts.trusted);
        let install = scoped(s, |s, wake| s.panel_scripts.install(wake));
        let cancel = scoped(s, |s, _| s.panel_scripts.close_review());
        let details = scoped_disclosure(s, |s, _| {
            s.panel_scripts.details_open = !s.panel_scripts.details_open
        });
        let replacement = host.replaces.as_ref().map(|old| {
            rune_theme_codenomad::catalogue::format(
                crate::strings::locale(),
                "panelExtensions.review.replaces",
                &[("name", &old.name), ("version", &old.version)],
            )
        });
        out.push(status_panel::extension_review(
            &format!("{} {} · {}", package.name, package.version, package.id),
            &format!(
                "{} · {} · API {}",
                package.author, package.license, package.api_version
            ),
            host.details_open
                .then_some((package.repository.as_str(), package.digest.as_str())),
            move |s: &mut State, tx| details(s, tx),
            replacement.as_deref(),
            t("panelExtensions.api4.permissions"),
            &permissions,
            t("panelExtensions.warning"),
            t("panelExtensions.trust"),
            host.trusted,
            t("panelExtensions.confirm"),
            t("panelExtensions.cancel"),
            busy,
            move |s: &mut State, tx| trust(s, tx),
            move |s: &mut State, tx| install(s, tx),
            move |s: &mut State, tx| cancel(s, tx),
        ));
        return out;
    }
    let refresh = scoped(s, |s, wake| s.panel_scripts.refresh(wake));
    let scope = s.input_scope.clone();
    let choose = Rc::new(move |s: &mut State, tx: &mut Tx| {
        if s.current_scope(&scope) {
            crate::panel_scripts::choose_zip(s, tx);
            tx.instant();
        }
    });
    let label = t("panelExtensions.catalog.search");
    let search =
        rune_theme_codenomad::git_panel::filter_input(&host.query, label, |s: &mut State| {
            &mut s.panel_scripts.query
        })
        .key("panel-extension-search");
    out.push(status_panel::extension_toolbar(
        search,
        t("instanceShell.rightPanel.actions.refresh"),
        host.reading() || host.busy(),
        move |s: &mut State, tx| refresh(s, tx),
        Some((t("panelExtensions.install"), busy, choose)),
    ));
    if matches!(host.catalogue, Catalogue::Failed) {
        out.push(status_panel::extension_note(
            "panel-extension-catalog-error",
            t("panelExtensions.catalog.error"),
            true,
        ));
    }
    let installed = host.installed();
    let offered = host.offered();
    let wanted = host.query.text.trim().to_lowercase();
    let listed: Vec<_> = installed
        .iter()
        .chain(
            offered
                .iter()
                .filter(|package| !installed.iter().any(|row| row.id == package.id)),
        )
        .filter(|package| {
            let entry = offered.iter().find(|entry| entry.id == package.id);
            format!(
                "{} {} {}",
                package.name,
                package.id,
                entry.map_or("", |entry| entry.description.as_str())
            )
            .to_lowercase()
            .contains(&wanted)
        })
        .collect();
    if listed.is_empty() && !host.reading() {
        out.push(status_panel::extension_note(
            "panel-extension-empty",
            t("panelExtensions.catalog.empty"),
            false,
        ));
    }
    for package in listed {
        let is_installed = installed.iter().any(|row| row.id == package.id);
        let entry = offered.iter().find(|entry| entry.id == package.id);
        let other = entry.filter(|entry| !is_installed || entry.digest != package.digest);
        let install_label = t(if is_installed {
            "panelExtensions.catalog.replace"
        } else {
            "panelExtensions.catalog.install"
        });
        let install = other
            .cloned()
            .map(|entry| scoped(s, move |s, _| s.panel_scripts.review(entry.clone())));
        let remove = is_installed.then(|| {
            let package = package.clone();
            scoped(s, move |s, _| s.panel_scripts.ask_removal(&package))
        });
        let asked = host
            .removal
            .as_ref()
            .is_some_and(|(id, digest)| *id == package.id && *digest == package.digest);
        let below = (is_installed && asked).then(|| {
            let confirm = scoped(s, |s, wake| s.panel_scripts.remove(wake));
            let cancel = scoped(s, |s, _| s.panel_scripts.removal = None);
            status_panel::extension_removal(
                t("panelExtensions.removeWarning"),
                t("panelExtensions.removeConfirm"),
                t("panelExtensions.cancel"),
                busy,
                move |s: &mut State, tx| confirm(s, tx),
                move |s: &mut State, tx| cancel(s, tx),
            )
        });
        let description = entry.map_or("", |entry| entry.description.as_str());
        out.push(status_panel::extension_row(
            &package.id,
            &package.name,
            &package.version,
            &format!(
                "{description}\n{}\n{}\n{}\n{}",
                package.id, package.author, package.repository, package.digest
            ),
            install.map(|press| (install_label, busy || host.reading(), press)),
            remove.map(|press| (t("panelExtensions.remove"), busy, press)),
            below,
        ));
    }
    out
}
fn read_string_array(value: Option<&serde_json::Value>) -> Vec<String> {
    value
        .and_then(serde_json::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

fn read_status_section_ids(value: Option<&serde_json::Value>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for raw in read_string_array(value) {
        let normalized = if raw == "yolo-mode" {
            SECTION_PERMISSIONS.to_owned()
        } else {
            raw
        };
        if seen.insert(normalized.clone()) {
            out.push(normalized);
        }
    }
    out
}

fn sort_by_order<T: Copy>(
    items: &[T],
    ordered_ids: &[String],
    id_of: fn(T) -> &'static str,
) -> Vec<T> {
    let has_rank = items
        .iter()
        .any(|item| ordered_ids.iter().any(|id| id == id_of(*item)));
    if !has_rank {
        return items.to_vec();
    }
    let mut ranked: Vec<(usize, T)> = Vec::new();
    let mut unranked: Vec<T> = Vec::new();
    for &item in items {
        let key = id_of(item);
        if let Some(pos) = ordered_ids.iter().position(|id| id == key) {
            ranked.push((pos, item));
        } else {
            unranked.push(item);
        }
    }
    ranked.sort_by_key(|(pos, _)| *pos);
    let mut result: Vec<T> = ranked.into_iter().map(|(_, item)| item).collect();
    result.extend(unranked);
    result
}

fn materialize_order(ordered_ids: &[String], displayed: &[&str]) -> Vec<String> {
    let mut order = Vec::new();
    for id in ordered_ids {
        if !order.contains(id) {
            order.push(id.clone());
        }
    }
    for (idx, &id) in displayed.iter().enumerate() {
        if order.iter().any(|entry| entry == id) {
            continue;
        }
        let insert_at = displayed[..idx]
            .iter()
            .rev()
            .find_map(|prev| order.iter().position(|entry| entry == *prev).map(|p| p + 1))
            .unwrap_or(0);
        order.insert(insert_at, id.to_owned());
    }
    order
}

fn reorder_items_at(
    ordered_ids: &[String],
    displayed: &[&str],
    source_id: &str,
    target_id: &str,
    after: bool,
) -> Vec<String> {
    let order = materialize_order(ordered_ids, displayed);
    if !displayed.contains(&source_id) || !displayed.contains(&target_id) || source_id == target_id
    {
        return order;
    }
    let mut next: Vec<String> = order
        .into_iter()
        .filter(|entry| entry != source_id)
        .collect();
    let Some(at) = next.iter().position(|entry| entry == target_id) else {
        return next;
    };
    let insert_at = if after { at + 1 } else { at };
    next.insert(insert_at, source_id.to_owned());
    next
}

fn reorder_items(
    ordered_ids: &[String],
    displayed: &[&str],
    source_id: &str,
    target_id: &str,
) -> Vec<String> {
    let order = materialize_order(ordered_ids, displayed);
    let Some(source_idx) = displayed.iter().position(|entry| *entry == source_id) else {
        return order;
    };
    let Some(target_idx) = displayed.iter().position(|entry| *entry == target_id) else {
        return order;
    };
    if source_id == target_id {
        return order;
    }
    let mut next: Vec<String> = order
        .into_iter()
        .filter(|entry| entry != source_id)
        .collect();
    let Some(at) = next.iter().position(|entry| entry == target_id) else {
        return next;
    };
    let insert_at = if source_idx < target_idx { at + 1 } else { at };
    next.insert(insert_at, source_id.to_owned());
    next
}

fn set_hidden(hidden_ids: &mut Vec<String>, id: &str, hidden: bool) -> bool {
    let present = hidden_ids.iter().any(|entry| entry == id);
    if hidden && !present {
        hidden_ids.push(id.to_owned());
        true
    } else if !hidden && present {
        hidden_ids.retain(|entry| entry != id);
        true
    } else {
        false
    }
}

#[cfg(target_arch = "wasm32")]
fn load_persisted() -> RightPanelCustomization {
    web_sys::window()
        .and_then(|w| w.local_storage().ok().flatten())
        .and_then(|storage| storage.get_item(STORAGE_KEY).ok().flatten())
        .map(|raw| RightPanelCustomization::parse(&raw))
        .unwrap_or_default()
}

#[cfg(target_arch = "wasm32")]
fn save_persisted(config: &RightPanelCustomization) {
    if let Some(raw) = config.to_json_string()
        && let Some(storage) = web_sys::window().and_then(|w| w.local_storage().ok().flatten())
    {
        let _ = storage.set_item(STORAGE_KEY, &raw);
    }
}

#[cfg(all(not(target_arch = "wasm32"), test))]
fn load_persisted() -> RightPanelCustomization {
    RightPanelCustomization::default()
}

#[cfg(all(not(target_arch = "wasm32"), test))]
fn save_persisted(_config: &RightPanelCustomization) {}

#[cfg(all(not(target_arch = "wasm32"), not(test)))]
fn persistence_path() -> Option<std::path::PathBuf> {
    if let Some(dir) = crate::platform::setting("RUNE_STATE_DIR").filter(|v| !v.is_empty()) {
        return Some(std::path::PathBuf::from(dir).join("right-panel-customization.json"));
    }
    crate::platform::setting("USERPROFILE")
        .or_else(|| crate::platform::setting("HOME"))
        .filter(|v| !v.is_empty())
        .map(|home| {
            std::path::PathBuf::from(home)
                .join(".config")
                .join("codenomad")
                .join("right-panel-customization.json")
        })
}

#[cfg(not(target_arch = "wasm32"))]
fn load_persisted_with(
    own_path: Option<&std::path::Path>,
    solid_seed: Option<(std::time::SystemTime, serde_json::Value)>,
) -> RightPanelCustomization {
    let own = own_path.and_then(|path| {
        let meta = std::fs::symlink_metadata(path).ok()?;
        if !meta.is_file() || meta.len() > 64 * 1024 {
            return None;
        }
        let raw = std::fs::read_to_string(path).ok()?;
        let parsed = serde_json::from_str::<serde_json::Value>(&raw).ok()?;
        if !parsed.is_object() {
            return None;
        }
        let mtime = meta.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH);
        Some((mtime, RightPanelCustomization::from_json(&parsed)))
    });
    let solid = solid_seed.and_then(|(mtime, value)| {
        RightPanelCustomization::from_layout_value(&value).map(|cfg| (mtime, cfg))
    });
    match (own, solid) {
        (Some((own_mtime, own_cfg)), Some((solid_mtime, solid_cfg))) => {
            if solid_mtime > own_mtime {
                solid_cfg
            } else {
                own_cfg
            }
        }
        (Some((_, own_cfg)), None) => own_cfg,
        (None, Some((_, solid_cfg))) => solid_cfg,
        (None, None) => RightPanelCustomization::default(),
    }
}

#[cfg(all(not(target_arch = "wasm32"), not(test)))]
fn load_persisted() -> RightPanelCustomization {
    let own_path = persistence_path();
    let solid_seed = crate::workspace::panel_layout::read_solid_layout_value(STORAGE_KEY);
    load_persisted_with(own_path.as_deref(), solid_seed)
}

#[cfg(all(not(target_arch = "wasm32"), not(test)))]
fn save_persisted(config: &RightPanelCustomization) {
    use std::sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    };
    static SAVE_SEQ: AtomicU64 = AtomicU64::new(0);
    static SAVE_LOCK: Mutex<()> = Mutex::new(());

    let Some(path) = persistence_path() else {
        return;
    };
    let Some(raw) = config.to_json_string() else {
        return;
    };
    let seq = SAVE_SEQ.fetch_add(1, Ordering::AcqRel) + 1;
    crate::platform::spawn(async move {
        let _ = tokio::task::spawn_blocking(move || {
            let _guard = SAVE_LOCK.lock().ok();
            if SAVE_SEQ.load(Ordering::Acquire) != seq {
                return;
            }
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let tmp = path.with_extension(format!("json.{seq}.tmp"));
            if std::fs::write(&tmp, raw.as_bytes()).is_ok() {
                let _ = std::fs::rename(&tmp, &path);
            }
        })
        .await;
    });
}

#[cfg(test)]
mod tests {
    use super::*;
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
    fn parses_legacy_yolo_mode_and_hides_mcp() {
        let raw = r#"{"statusSectionOrder":["yolo-mode","provider-usage","tokens","plugins"],"hiddenStatusSectionIds":["mcp"],"tabOrder":["files","status"]}"#;
        let cfg = RightPanelCustomization::parse(raw);
        let visible = cfg.ordered_visible_sections(&CORE_STATUS_SECTION_IDS);
        assert_eq!(
            visible,
            vec![
                SECTION_PERMISSIONS,
                SECTION_PROVIDER_USAGE,
                SECTION_TOKENS,
                SECTION_PLUGINS,
                SECTION_GOAL,
                SECTION_AUTOMATIONS,
                SECTION_BACKGROUND_PROCESSES
            ]
        );
        let tabs = cfg.ordered_visible_tabs(&[
            RightPanelTab::Status,
            RightPanelTab::Files,
            RightPanelTab::Missions,
        ]);
        assert_eq!(
            tabs,
            vec![
                RightPanelTab::Files,
                RightPanelTab::Status,
                RightPanelTab::Missions
            ]
        );
    }

    #[test]
    fn prevents_hiding_last_section_or_status_tab_and_reorders_neighbors() {
        let mut cfg = RightPanelCustomization::default();
        assert!(!cfg.set_tab_hidden("status", true));
        assert!(cfg.set_section_hidden(&CORE_STATUS_SECTION_IDS, SECTION_MCP, true));
        let displayed = cfg.ordered_visible_sections(&CORE_STATUS_SECTION_IDS);
        assert!(cfg.move_status_section(&displayed, SECTION_PLUGINS, -1));
        let after = cfg.ordered_visible_sections(&CORE_STATUS_SECTION_IDS);
        assert_eq!(
            after,
            vec![
                SECTION_GOAL,
                SECTION_AUTOMATIONS,
                SECTION_TOKENS,
                SECTION_PERMISSIONS,
                SECTION_PROVIDER_USAGE,
                SECTION_PLUGINS,
                SECTION_BACKGROUND_PROCESSES
            ]
        );
        for id in [
            SECTION_GOAL,
            SECTION_AUTOMATIONS,
            SECTION_TOKENS,
            SECTION_PERMISSIONS,
            SECTION_PLUGINS,
            SECTION_BACKGROUND_PROCESSES,
        ] {
            assert!(cfg.set_section_hidden(&CORE_STATUS_SECTION_IDS, id, true));
        }
        assert!(
            !cfg.set_section_hidden(&CORE_STATUS_SECTION_IDS, SECTION_PROVIDER_USAGE, true),
            "cannot hide the last visible status section"
        );
    }

    #[test]
    fn global_customization_survives_tab_services_swap() {
        reset();
        let mut tab_a = crate::shell::status_services::Services::default();
        let mut tab_b = crate::shell::status_services::Services::default();
        assert!(mutate(|cfg| cfg.set_section_hidden(
            &CORE_STATUS_SECTION_IDS,
            SECTION_MCP,
            true
        )));
        // Simulate workspace tab swap (std::mem::take of Services).
        std::mem::swap(&mut tab_a, &mut tab_b);
        let _fresh_tab = std::mem::take(&mut tab_a);
        assert!(
            current().is_section_hidden(SECTION_MCP),
            "global customization must not be overwritten or lost when workspace tabs swap Services"
        );
        reset();
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn loads_solid_client_state_payload_and_respects_newer_mtime() {
        let solid_raw = serde_json::json!(
            r#"{"tabOrder":["status","files","missions"],"hiddenTabIds":[],"statusSectionOrder":["permissions","provider-usage","tokens","plugins","background-processes"],"hiddenStatusSectionIds":["mcp"]}"#
        );
        let parsed = RightPanelCustomization::from_layout_value(&solid_raw)
            .expect("Solid stringified JSON must parse");
        assert_eq!(
            parsed.ordered_visible_sections(&CORE_STATUS_SECTION_IDS),
            vec![
                SECTION_PERMISSIONS,
                SECTION_PROVIDER_USAGE,
                SECTION_TOKENS,
                SECTION_PLUGINS,
                SECTION_BACKGROUND_PROCESSES,
                SECTION_GOAL,
                SECTION_AUTOMATIONS,
            ]
        );
        assert!(parsed.is_section_hidden(SECTION_MCP));

        let root = std::env::temp_dir().join(format!(
            "codenomad-right-panel-st5-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let own_path = root.join("right-panel-customization.json");

        // 1. No Rune file yet -> Solid seed wins.
        let now = std::time::SystemTime::now();
        let loaded = load_persisted_with(Some(&own_path), Some((now, solid_raw.clone())));
        assert_eq!(
            loaded.ordered_visible_sections(&CORE_STATUS_SECTION_IDS),
            vec![
                SECTION_PERMISSIONS,
                SECTION_PROVIDER_USAGE,
                SECTION_TOKENS,
                SECTION_PLUGINS,
                SECTION_BACKGROUND_PROCESSES,
                SECTION_GOAL,
                SECTION_AUTOMATIONS,
            ]
        );

        // 2. Existing Rune file + newer Solid seed -> Solid seed wins.
        std::fs::write(
            &own_path,
            r#"{"statusSectionOrder":["tokens","mcp"],"hiddenStatusSectionIds":[]}"#,
        )
        .unwrap();
        let future = now + std::time::Duration::from_secs(60);
        let from_newer_solid =
            load_persisted_with(Some(&own_path), Some((future, solid_raw.clone())));
        assert!(from_newer_solid.is_section_hidden(SECTION_MCP));

        // 3. Existing Rune file + older Solid seed -> Rune file wins.
        let past = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1);
        let from_newer_rune = load_persisted_with(Some(&own_path), Some((past, solid_raw)));
        assert!(!from_newer_rune.is_section_hidden(SECTION_MCP));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn keyboard_escape_from_customization_popover_restores_visible_focus_on_toggle() {
        let mut s = crate::init();
        crate::gallery::shell::fixture(&mut s);
        let mut rt =
            rune::Runtime::new(s, crate::view, (1400.0, 880.0), rune::Env::new(false, 1.0));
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
        let expected_copy = crate::strings::with_locale("en", || {
            t("missions.activation.disableConfirm").to_owned()
        });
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

    #[cfg(not(target_arch = "wasm32"))]
    fn missions_popover_runtime(backend: Option<Backend>) -> rune::Runtime<State> {
        let mut state = crate::init();
        if let Some(backend) = backend {
            state.status_services.bind(&backend);
        }
        state.status_services.customize.popover_open = true;
        let mut rt = rune::Runtime::new(
            state,
            |s, _| {
                crate::strings::with_locale("en", || {
                    rune::el().full_width().full_height().children(popover_view(
                        s,
                        360.0,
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
        rt
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn sample_missions_activation_reply(dir: &str, enabled: bool) -> serde_json::Value {
        serde_json::json!({
            "snapshot": {
                "location": { "directory": dir },
                "targets": [
                    {
                        "scope": "global",
                        "path": "/home/u/.config/opencode/opencode.json",
                        "exists": true
                    }
                ],
                "runtime": [],
                "configured": { "rules": [], "sources": [] },
                "controls": [
                    {
                        "id": MISSIONS_PLUGIN_ID,
                        "builtin": false,
                        "orphan": false,
                        "managedBy": "codenomad",
                        "effective": if enabled { "enabled" } else { "disabled" },
                        "global": if enabled { "enabled" } else { "disabled" },
                        "project": "default"
                    }
                ]
            },
            "reloadPending": false
        })
    }

    #[cfg(not(target_arch = "wasm32"))]
    async fn wait_missions_activation_settled(state: &mut State) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while state
            .status_services
            .customize
            .missions_activation
            .is_some()
        {
            let _ = crate::strings::with_locale("en", || poll(state));
            if state
                .status_services
                .customize
                .missions_activation
                .is_none()
            {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for Missions plugin activation"
            );
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn missions_disable_confirm_and_reenable_mutate_global_plugin_activation() {
        reset();
        crate::platform::block_on(async {
            let http = crate::files::test_http::Http::new().await;
            let mut backend = http.backend.clone();
            backend.session_directory = Some("/repo".into());
            let mut rt = missions_popover_runtime(Some(backend));

            // Click Missions -> opens confirmation dialog without sending any HTTP request yet.
            let (x, y) = rt.find("customize-tab-missions").unwrap();
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.02);
            assert!(
                rt.state
                    .status_services
                    .customize
                    .missions_activation
                    .is_none()
            );

            // Confirm disable -> dispatches PATCH /api/workspaces/owned/plugin-controls (enabled: false).
            let (ok_x, ok_y) = rt.find("customize-missions-disable-confirm").unwrap();
            rt.pointer_down(ok_x, ok_y);
            rt.pointer_up(ok_x, ok_y);
            rt.frame(0.02);
            assert!(current().is_tab_hidden("missions"));

            let disable_req = http.accept().await;
            assert!(
                disable_req
                    .header
                    .starts_with("PATCH /api/workspaces/owned/plugin-controls "),
                "{}",
                disable_req.header
            );
            assert_eq!(
                disable_req.body,
                serde_json::json!({
                    "location": { "directory": "/repo" },
                    "pluginId": MISSIONS_PLUGIN_ID,
                    "scope": "global",
                    "enabled": false,
                    "managedBy": "codenomad",
                })
            );
            disable_req
                .reply(200, sample_missions_activation_reply("/repo", false))
                .await;
            wait_missions_activation_settled(&mut rt.state).await;
            assert!(rt.state.notifications.queued_messages().is_empty());

            // Direct re-enable -> dispatches PATCH /api/workspaces/owned/plugin-controls (enabled: true).
            let (x, y) = rt.find("customize-tab-missions").unwrap();
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.02);
            assert!(!current().is_tab_hidden("missions"));

            let enable_req = http.accept().await;
            assert!(
                enable_req
                    .header
                    .starts_with("PATCH /api/workspaces/owned/plugin-controls "),
                "{}",
                enable_req.header
            );
            assert_eq!(
                enable_req.body,
                serde_json::json!({
                    "location": { "directory": "/repo" },
                    "pluginId": MISSIONS_PLUGIN_ID,
                    "scope": "global",
                    "enabled": true,
                    "managedBy": "codenomad",
                })
            );
            enable_req
                .reply(200, sample_missions_activation_reply("/repo", true))
                .await;
            wait_missions_activation_settled(&mut rt.state).await;
            assert!(rt.state.notifications.queued_messages().is_empty());
        });
        reset();
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn missions_activation_failure_emits_opencode_error_notification_and_fences_scope_switch() {
        reset();
        crate::platform::block_on(async {
            let http = crate::files::test_http::Http::new().await;
            let mut backend = http.backend.clone();
            backend.session_directory = Some("/repo".into());
            let mut rt = missions_popover_runtime(Some(backend.clone()));

            // 1. Confirmed disable fails with HTTP 500 -> emits formatted save error toast.
            let (x, y) = rt.find("customize-tab-missions").unwrap();
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.02);
            let (ok_x, ok_y) = rt.find("customize-missions-disable-confirm").unwrap();
            rt.pointer_down(ok_x, ok_y);
            rt.pointer_up(ok_x, ok_y);
            rt.frame(0.02);

            let disable_req = http.accept().await;
            disable_req
                .reply(500, serde_json::json!({ "error": "boom" }))
                .await;
            wait_missions_activation_settled(&mut rt.state).await;

            let expected_msg = crate::strings::with_locale("en", missions_save_error_message);
            assert_eq!(expected_msg, "Could not save Missions in Global.");
            assert_eq!(
                rt.state.notifications.queued_messages(),
                vec![(
                    crate::shell::notifications::Category::Opencode,
                    expected_msg.clone()
                )]
            );

            // 2. Direct re-enable fails with HTTP 500 -> emits second save error toast.
            let (x, y) = rt.find("customize-tab-missions").unwrap();
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.02);
            let enable_req = http.accept().await;
            enable_req
                .reply(500, serde_json::json!({ "error": "boom" }))
                .await;
            wait_missions_activation_settled(&mut rt.state).await;
            assert_eq!(
                rt.state.notifications.queued_messages(),
                vec![
                    (
                        crate::shell::notifications::Category::Opencode,
                        expected_msg.clone()
                    ),
                    (
                        crate::shell::notifications::Category::Opencode,
                        expected_msg
                    ),
                ]
            );

            // 3. Switching workspace while a Missions mutation is in flight fences out late errors.
            let (x, y) = rt.find("customize-tab-missions").unwrap();
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.02);
            let (ok_x, ok_y) = rt.find("customize-missions-disable-confirm").unwrap();
            rt.pointer_down(ok_x, ok_y);
            rt.pointer_up(ok_x, ok_y);
            rt.frame(0.02);
            let stale_req = http.accept().await;
            let mut other_backend = backend;
            other_backend.workspace = "other".into();
            other_backend.session_directory = Some("/repo-other".into());
            rt.state.status_services.bind(&other_backend);
            stale_req
                .reply(500, serde_json::json!({ "error": "late" }))
                .await;
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            let _ = crate::strings::with_locale("en", || poll(&mut rt.state));
            assert_eq!(rt.state.notifications.queued_messages().len(), 2);
        });
        reset();
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn missions_activation_fallback_dispatches_plugins_revalidation_in_same_poll_tick() {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };

        reset();
        crate::platform::block_on(async {
            let http = crate::files::test_http::Http::new().await;
            let mut backend = http.backend.clone();
            backend.session.clear();
            backend.session_directory = Some("/repo".into());

            let mut s = crate::init();
            let mut launcher = crate::launcher::Launcher::fixture();
            launcher.project = Some(crate::catalog::Project {
                id: "owned".into(),
                path: "/repo".into(),
                temporary: false,
            });
            s.screen = crate::Screen::Chat {
                launcher: Some(Box::new(launcher)),
            };
            s.status_services.fold_mcp();
            s.status_services.background_shells.expanded = false;
            s.status_services.bind(&backend);
            s.status_services.online(true);
            let mut tx = Tx::default();
            let _ = s.shell.measure(1400.0, 880.0, false, false, &mut tx);
            assert!(
                crate::shell::right_panel_visible(&s),
                "right panel must be visible for status_services::poll"
            );

            let woken = Arc::new(AtomicBool::new(false));
            let wake_flag = woken.clone();
            s.wake = Arc::new(move || {
                wake_flag.store(true, Ordering::Release);
            });

            // 1. Complete the sole initial PluginsPanel GET so it is settled and idle.
            let _ = crate::strings::with_locale("en", || {
                crate::shell::status_services::poll(&mut s, 1.0, &mut tx)
            });
            let initial_get = http.accept().await;
            assert!(
                initial_get
                    .header
                    .starts_with("GET /api/workspaces/owned/plugin-controls?directory=%2Frepo "),
                "{}",
                initial_get.header
            );
            let snapshot = sample_missions_activation_reply("/repo", true)["snapshot"].clone();
            initial_get.reply(200, snapshot).await;
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
            while !woken.load(Ordering::Acquire) {
                assert!(
                    std::time::Instant::now() < deadline,
                    "timed out waiting for initial plugin controls snapshot"
                );
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
            let _ = crate::strings::with_locale("en", || {
                crate::shell::status_services::poll(&mut s, 1.1, &mut tx)
            });
            assert!(!s.status_services.plugins.reading());

            // 2. Dispatch Missions Global disable PATCH and return HTTP 500 (fallback Err(_) path).
            woken.store(false, Ordering::Release);
            dispatch_missions_activation(&mut s, false);
            let patch_req = http.accept().await;
            assert!(
                patch_req
                    .header
                    .starts_with("PATCH /api/workspaces/owned/plugin-controls "),
                "{}",
                patch_req.header
            );
            patch_req
                .reply(500, serde_json::json!({ "error": "boom" }))
                .await;

            // Wait for the background task's single wake().
            let wake_deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
            while !woken.load(Ordering::Acquire) {
                assert!(
                    std::time::Instant::now() < wake_deadline,
                    "timed out waiting for Missions activation wake"
                );
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }

            // 3. A SINGLE status_services::poll call must settle Missions AND immediately start
            //    the follow-up GET /api/workspaces/owned/plugin-controls in the same tick.
            let changed = crate::strings::with_locale("en", || {
                crate::shell::status_services::poll(&mut s, 2.0, &mut tx)
            });
            assert!(changed);
            assert!(s.status_services.customize.missions_activation.is_none());
            assert!(
                s.status_services.plugins.reading(),
                "PluginsPanel must start revalidation GET during the same status_services::poll tick"
            );

            let revalidation_get = tokio::time::timeout(
                std::time::Duration::from_secs(2),
                http.accept(),
            )
            .await
            .expect("follow-up GET /api/workspaces/owned/plugin-controls was not dispatched on the same poll tick");
            assert!(
                revalidation_get
                    .header
                    .starts_with("GET /api/workspaces/owned/plugin-controls?directory=%2Frepo "),
                "{}",
                revalidation_get.header
            );
            let snapshot = sample_missions_activation_reply("/repo", true)["snapshot"].clone();
            revalidation_get.reply(200, snapshot).await;
        });
        reset();
    }
}
