//! Right-panel customization (ST5 & ST6): tab and Status section order/visibility,
//! drag-reorder and keyboard-reorder state, Solid-compatible JSON persistence, and popover view.

use crate::{State, strings::t, workspace::RightPanelTab};
use rune::{El, Tx};
use rune_theme_codenomad::status_panel;
use std::{collections::HashSet, rc::Rc};

pub(crate) const STORAGE_KEY: &str = "opencode-session-right-panel-customization-v1";
pub(crate) const SECTION_TOKENS: &str = "tokens";
pub(crate) const SECTION_PERMISSIONS: &str = "permissions";
pub(crate) const SECTION_PROVIDER_USAGE: &str = "provider-usage";
pub(crate) const SECTION_MCP: &str = "mcp";
pub(crate) const SECTION_PLUGINS: &str = "plugins";

pub(crate) const CORE_STATUS_SECTION_IDS: [&str; 5] = [
    SECTION_TOKENS,
    SECTION_PERMISSIONS,
    SECTION_PROVIDER_USAGE,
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

pub(crate) struct CustomizationState {
    pub(crate) config: RightPanelCustomization,
    pub(crate) popover_open: bool,
    pub(crate) status_group_expanded: bool,
    pub(crate) dragging_section: Option<&'static str>,
}

impl Default for CustomizationState {
    fn default() -> Self {
        Self {
            config: load_persisted(),
            popover_open: false,
            status_group_expanded: true,
            dragging_section: None,
        }
    }
}

impl CustomizationState {
    pub(crate) fn persist(&self) {
        save_persisted(&self.config);
    }

    pub(crate) fn reset(&mut self) {
        self.config = RightPanelCustomization::default();
        self.persist();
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
            }
            status_panel::SectionDrag::Step(dir) => {
                if self.config.move_status_section(displayed, section_id, dir) {
                    self.persist();
                }
            }
            status_panel::SectionDrag::End => {
                self.dragging_section = None;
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
        SECTION_TOKENS => "instanceShell.rightPanel.sections.tokens",
        SECTION_PERMISSIONS => "permissions.title",
        SECTION_PROVIDER_USAGE => "providerUsage.title",
        SECTION_MCP => "instanceShell.rightPanel.sections.mcp",
        SECTION_PLUGINS => "instanceShell.rightPanel.sections.plugins",
        _ => "instanceShell.rightPanel.tabs.status",
    })
}

pub(super) fn popover_view(
    s: &State,
    available_tabs: &[RightPanelTab],
    available_sections: &[&'static str],
) -> Option<El> {
    let state = &s.status_services.customize;
    if !state.popover_open {
        return None;
    }

    let ordered_tabs = state.config.ordered_all_tabs(available_tabs);
    let ordered_sections = state.config.ordered_all_sections(available_sections);
    let visible_sections = state.config.ordered_visible_sections(available_sections);
    let visible_section_count = visible_sections.len();

    let mut rows = Vec::new();
    for tab in ordered_tabs {
        if tab == RightPanelTab::Status {
            let scope = s.input_scope.clone();
            rows.push(status_panel::customization_status_parent_row(
                tab_label(tab),
                state.status_group_expanded,
                move |s: &mut State, _tx| {
                    if s.current_scope(&scope) {
                        s.status_services.customize.status_group_expanded =
                            !s.status_services.customize.status_group_expanded;
                    }
                },
            ));
            if state.status_group_expanded {
                let displayed: Vec<&'static str> = ordered_sections.clone();
                let total = displayed.len();
                for (idx, section_id) in displayed.iter().copied().enumerate() {
                    let visible = !state.config.is_section_hidden(section_id);
                    let disable_hide = visible && visible_section_count <= 1;
                    let label = section_label(section_id);
                    let avail_copy: Vec<&'static str> = available_sections.to_vec();
                    let scope_toggle = s.input_scope.clone();
                    let scope_up = s.input_scope.clone();
                    let scope_down = s.input_scope.clone();
                    let disp_up = displayed.clone();
                    let disp_down = displayed.clone();

                    let up_label = t("instanceShell.rightPanel.customize.moveStatusSectionUp")
                        .replace("{label}", label);
                    let down_label = t("instanceShell.rightPanel.customize.moveStatusSectionDown")
                        .replace("{label}", label);

                    let on_up: Rc<dyn Fn(&mut State, &mut Tx)> = Rc::new(move |s, _tx| {
                        if s.current_scope(&scope_up)
                            && s.status_services
                                .customize
                                .config
                                .move_status_section(&disp_up, section_id, -1)
                        {
                            s.status_services.customize.persist();
                        }
                    });
                    let on_down: Rc<dyn Fn(&mut State, &mut Tx)> = Rc::new(move |s, _tx| {
                        if s.current_scope(&scope_down)
                            && s.status_services
                                .customize
                                .config
                                .move_status_section(&disp_down, section_id, 1)
                        {
                            s.status_services.customize.persist();
                        }
                    });

                    rows.push(status_panel::customization_item_row(
                        format!("customize-section-{section_id}"),
                        label,
                        visible,
                        disable_hide,
                        true,
                        move |s: &mut State, _tx| {
                            if s.current_scope(&scope_toggle)
                                && s.status_services.customize.config.set_section_hidden(
                                    &avail_copy,
                                    section_id,
                                    visible,
                                )
                            {
                                s.status_services.customize.persist();
                            }
                        },
                        Some((
                            &up_label,
                            idx > 0,
                            on_up,
                            &down_label,
                            idx + 1 < total,
                            on_down,
                        )),
                    ));
                }
            }
        } else {
            let id = tab_id(tab);
            let visible = !state.config.is_tab_hidden(id);
            let scope = s.input_scope.clone();
            rows.push(status_panel::customization_item_row(
                format!("customize-tab-{id}"),
                tab_label(tab),
                visible,
                false,
                false,
                move |s: &mut State, tx| {
                    if s.current_scope(&scope)
                        && s.status_services
                            .customize
                            .config
                            .set_tab_hidden(id, visible)
                    {
                        s.status_services.customize.persist();
                        if visible && crate::workspace::right_panel_tab(s) == tab {
                            crate::workspace::set_right_panel_tab(s, RightPanelTab::Status);
                        }
                        tx.instant();
                    }
                },
                None,
            ));
        }
    }

    let scope_reset = s.input_scope.clone();
    let scope_dismiss = s.input_scope.clone();
    Some(status_panel::customization_popover(
        t("instanceShell.rightPanel.customize.title"),
        rows,
        t("instanceShell.rightPanel.customize.reset"),
        move |s: &mut State, tx| {
            if s.current_scope(&scope_reset) {
                s.status_services.customize.reset();
                tx.instant();
            }
        },
        move |s: &mut State, tx| {
            if s.current_scope(&scope_dismiss) {
                s.status_services.customize.popover_open = false;
                tx.return_focus("right-panel-customize-toggle", false);
            }
        },
    ))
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
    if let Some(explicit) =
        std::env::var_os("CODENOMAD_RIGHT_PANEL_CUSTOMIZATION_PATH").filter(|v| !v.is_empty())
    {
        return Some(std::path::PathBuf::from(explicit));
    }
    if let Some(dir) = std::env::var_os("RUNE_STATE_DIR").filter(|v| !v.is_empty()) {
        return Some(std::path::PathBuf::from(dir).join("right-panel-customization.json"));
    }
    if let Some(cfg) = std::env::var_os("CODENOMAD_CONFIG").filter(|v| !v.is_empty())
        && let Some(parent) = std::path::Path::new(&cfg).parent()
    {
        return Some(parent.join("right-panel-customization.json"));
    }
    user_home_dir().map(|home| {
        home.join(".config")
            .join("codenomad")
            .join("right-panel-customization.json")
    })
}

#[cfg(all(not(target_arch = "wasm32"), not(test)))]
fn user_home_dir() -> Option<std::path::PathBuf> {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
}

#[cfg(all(not(target_arch = "wasm32"), not(test)))]
fn load_from_client_state() -> Option<RightPanelCustomization> {
    let path = std::env::var_os("CODENOMAD_CLIENT_STATE_PATH")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("APPDATA")
                .filter(|v| !v.is_empty())
                .map(|dir| {
                    std::path::PathBuf::from(dir)
                        .join("ai.neuralnomads.codenomad.client")
                        .join("client-state.json")
                })
        })?;
    let raw = std::fs::read_to_string(path).ok()?;
    let json: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let entry = json
        .pointer(&format!("/snapshot/layout/{STORAGE_KEY}"))
        .or_else(|| json.pointer(&format!("/layout/{STORAGE_KEY}")))?;
    match entry {
        serde_json::Value::String(s) => Some(RightPanelCustomization::parse(s)),
        serde_json::Value::Object(_) => Some(RightPanelCustomization::from_json(entry)),
        _ => None,
    }
}

#[cfg(all(not(target_arch = "wasm32"), not(test)))]
fn load_from_config_yaml() -> Option<RightPanelCustomization> {
    let path = std::env::var_os("CODENOMAD_CONFIG")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| {
            user_home_dir().map(|home| home.join(".config").join("codenomad").join("config.yaml"))
        })?;
    let raw = std::fs::read_to_string(path).ok()?;
    parse_config_yaml_customization(&raw)
}

pub(crate) fn parse_config_yaml_customization(raw: &str) -> Option<RightPanelCustomization> {
    // Support JSON-encoded rightPanelCustomization value in config.yaml (either top-level or under preferences).
    for line in raw.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed
            .strip_prefix("rightPanelCustomization:")
            .or_else(|| trimmed.strip_prefix("\"opencode-session-right-panel-customization-v1\":"))
            .or_else(|| trimmed.strip_prefix("opencode-session-right-panel-customization-v1:"))
        {
            let value = rest.trim();
            if value.is_empty() {
                continue;
            }
            if let Ok(unquoted) = serde_json::from_str::<String>(value) {
                return Some(RightPanelCustomization::parse(&unquoted));
            }
            let unquoted = value.trim_matches('\'').trim_matches('"');
            if unquoted.starts_with('{') {
                return Some(RightPanelCustomization::parse(unquoted));
            }
        }
    }
    None
}

#[cfg(all(not(target_arch = "wasm32"), not(test)))]
fn load_persisted() -> RightPanelCustomization {
    if let Some(path) = persistence_path()
        && let Ok(raw) = std::fs::read_to_string(&path)
    {
        return RightPanelCustomization::parse(&raw);
    }
    if let Some(cfg) = load_from_client_state() {
        return cfg;
    }
    if let Some(cfg) = load_from_config_yaml() {
        return cfg;
    }
    RightPanelCustomization::default()
}

#[cfg(all(not(target_arch = "wasm32"), not(test)))]
fn save_persisted(config: &RightPanelCustomization) {
    let Some(path) = persistence_path() else {
        return;
    };
    let Some(raw) = config.to_json_string() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, raw.as_bytes()).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
                SECTION_PLUGINS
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
                SECTION_TOKENS,
                SECTION_PERMISSIONS,
                SECTION_PLUGINS,
                SECTION_PROVIDER_USAGE
            ]
        );
        for id in [SECTION_TOKENS, SECTION_PERMISSIONS, SECTION_PLUGINS] {
            assert!(cfg.set_section_hidden(&CORE_STATUS_SECTION_IDS, id, true));
        }
        assert!(
            !cfg.set_section_hidden(&CORE_STATUS_SECTION_IDS, SECTION_PROVIDER_USAGE, true),
            "cannot hide the last visible status section"
        );
    }

    #[test]
    fn parses_yaml_customization_line() {
        let yaml = "preferences:\n  rightPanelCustomization: '{\"statusSectionOrder\":[\"permissions\",\"tokens\"],\"hiddenStatusSectionIds\":[\"mcp\"]}'\n";
        let cfg = parse_config_yaml_customization(yaml).expect("yaml customization");
        assert_eq!(cfg.hidden_status_section_ids, vec!["mcp"]);
        assert_eq!(cfg.status_section_order, vec!["permissions", "tokens"]);
    }
}
