use crate::strings::t;
use serde_json::{Value, json};

pub(super) const PRESETS: [&str; 4] = ["nothing", "minimal", "balanced", "everything"];
pub(super) const PRESETS_WITH_CUSTOM: [&str; 5] =
    ["nothing", "minimal", "balanced", "everything", "custom"];

pub(super) fn preset_label(preset: &str) -> &'static str {
    t(&format!("settings.behavior.expansionPreset.{preset}.title"))
}

pub(super) fn row_label(row: Row) -> &'static str {
    match row {
        Row::Thinking | Row::ThinkingVisible | Row::ThinkingDefault => {
            t("settings.behavior.expansionDefaults.thinking")
        }
        Row::Diagnostics => t("settings.behavior.diagnosticsDefault.title"),
        Row::Inputs => t("settings.behavior.toolInputsVisibility.title"),
        Row::Usage | Row::UsageVisible | Row::UsageDefault => {
            t("settings.behavior.usageMetrics.title")
        }
        Row::System => t("transcriptFilters.systemMessages"),
        Row::Groups => t("transcriptFilters.toolGroups"),
        Row::Tool("other") => t("settings.behavior.expansionDefaults.otherTools"),
        Row::Tool("bash") => "shell",
        Row::Tool("task") => "subagent",
        Row::Tool(id) => id,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum Row {
    Thinking,
    ThinkingVisible,
    ThinkingDefault,
    Diagnostics,
    Inputs,
    Usage,
    UsageVisible,
    UsageDefault,
    System,
    Groups,
    Tool(&'static str),
}

pub(super) const TOOLS: &[&str] = &[
    "bash",
    "read",
    "write",
    "edit",
    "patch",
    "webfetch",
    "websearch",
    "glob",
    "grep",
    "task",
    "execute",
    "skill",
    "question",
    "invalid",
    "other",
];
const DETAILS: [Row; 6] = [
    Row::Thinking,
    Row::Diagnostics,
    Row::Inputs,
    Row::Usage,
    Row::System,
    Row::Groups,
];
pub(super) const ROW_COUNT: usize = DETAILS.len() + TOOLS.len();

impl Row {
    pub(super) fn control_key(self) -> &'static str {
        self.key()
    }

    pub(super) fn all() -> impl Iterator<Item = Self> {
        DETAILS
            .into_iter()
            .chain(TOOLS.iter().copied().map(Self::Tool))
    }

    fn key(self) -> &'static str {
        match self {
            Self::Thinking | Self::ThinkingVisible => "showThinkingBlocks",
            Self::ThinkingDefault => "thinkingBlocksExpansion",
            Self::Diagnostics => "diagnosticsExpansion",
            Self::Inputs => "toolInputsVisibility",
            Self::Usage | Self::UsageVisible => "showUsageMetrics",
            Self::UsageDefault => "usageMetricsExpansion",
            Self::System => "systemMessagesVisibility",
            Self::Groups => "toolGroupVisibility",
            Self::Tool(id) => id,
        }
    }

    pub(crate) fn tool_key(name: &str) -> &'static str {
        match Self::tool(name) {
            Self::Tool(id) => id,
            _ => "other",
        }
    }

    pub(crate) fn timeline_key(self) -> Option<&'static str> {
        match self {
            Self::Thinking | Self::ThinkingVisible | Self::ThinkingDefault => Some("thinking"),
            Self::System => Some("system"),
            Self::Tool(id) => Some(id),
            Self::Diagnostics
            | Self::Inputs
            | Self::Usage
            | Self::UsageVisible
            | Self::UsageDefault
            | Self::Groups => None,
        }
    }

    pub(crate) fn tool(name: &str) -> Self {
        Self::Tool(match name {
            "shell" => "bash",
            "subagent" => "task",
            name => TOOLS
                .iter()
                .copied()
                .find(|id| *id == name)
                .unwrap_or("other"),
        })
    }

    pub(super) fn preset_mode(self, preset: &str) -> &'static str {
        match self {
            Self::Thinking | Self::Usage | Self::System => {
                if preset == "everything" {
                    "expanded"
                } else {
                    "hidden"
                }
            }
            Self::Diagnostics => match preset {
                "nothing" => "hidden",
                "minimal" => "collapsed",
                _ => "expanded",
            },
            Self::Inputs => match preset {
                "nothing" | "minimal" => "hidden",
                "balanced" => "collapsed",
                _ => "expanded",
            },
            Self::Groups => groups_default(preset),
            Self::Tool(id) => tool_default(preset, id),
            Self::ThinkingDefault => {
                if preset == "everything" {
                    "expanded"
                } else {
                    "collapsed"
                }
            }
            Self::ThinkingVisible | Self::UsageVisible => {
                if preset == "everything" {
                    "visible"
                } else {
                    "hidden"
                }
            }
            Self::UsageDefault => usage_default(preset),
        }
    }

    pub(super) fn mode(self, settings: &Value) -> &'static str {
        let preset = saved_preset(settings);
        let defaults = &settings["toolCallExpansionDefaults"];
        match self {
            Self::ThinkingVisible | Self::UsageVisible => {
                if settings[self.key()] == true {
                    "visible"
                } else {
                    "hidden"
                }
            }
            Self::ThinkingDefault => thinking(settings),
            Self::UsageDefault => usage_expansion(settings),
            Self::Thinking if settings[self.key()] == true => thinking(settings),
            Self::Usage if settings[self.key()] == true => usage_expansion(settings),
            Self::Thinking | Self::Usage => "hidden",
            Self::Tool(id) => visibility(&defaults["tools"][id])
                .or_else(|| (preset != "custom").then(|| tool_default(preset, id)))
                .or_else(|| {
                    (defaults["preset"] == "detailed" && matches!(id, "read" | "skill" | "invalid"))
                        .then_some("collapsed")
                })
                .or_else(|| visibility(&defaults["tools"]["other"]))
                .unwrap_or_else(|| {
                    if defaults["preset"] == "detailed" {
                        "expanded"
                    } else {
                        expansion(&settings["toolOutputExpansion"]).unwrap_or("expanded")
                    }
                }),
            Self::Groups => visibility(&settings[self.key()]).unwrap_or(groups_default(preset)),
            Self::Diagnostics => visibility(&settings[self.key()]).unwrap_or("expanded"),
            Self::Inputs => visibility(&settings[self.key()]).unwrap_or("collapsed"),
            Self::System => visibility(&settings[self.key()]).unwrap_or("hidden"),
        }
    }

    pub(super) fn needs_fresh_snapshot(self, mode: &str) -> bool {
        matches!(self, Self::Thinking | Self::ThinkingDefault | Self::Tool(_))
            || (self == Self::Usage && mode == "hidden")
    }

    pub(super) fn is_quick_choice(self) -> bool {
        matches!(
            self,
            Self::ThinkingVisible | Self::ThinkingDefault | Self::UsageVisible
        )
    }

    pub(super) fn put(self, patch: &mut Value, saved: &Value, mode: &'static str, atomic: bool) {
        let preset = saved_preset(saved);
        match self {
            Self::ThinkingVisible | Self::UsageVisible => {
                patch[self.key()] = json!(mode == "visible");
            }
            Self::Usage => {
                // On atomic servers, hiding leaves usageMetricsExpansion untouched so concurrent
                // updates survive; legacy servers without server-side preservation need the
                // pre-hide default materialized in the PATCH.
                patch[self.key()] = json!(mode != "hidden");
                if mode != "hidden" {
                    patch["usageMetricsExpansion"] = json!(mode);
                } else if !atomic && expansion(&saved["usageMetricsExpansion"]).is_none() {
                    patch["usageMetricsExpansion"] = json!(usage_default(preset));
                }
            }
            Self::Thinking | Self::ThinkingDefault => {
                if !atomic {
                    materialize_legacy_custom_defaults(patch, saved, preset, None);
                }
                if self == Self::Thinking {
                    patch["showThinkingBlocks"] = json!(mode != "hidden");
                }
                patch["toolCallExpansionDefaults"]["preset"] = json!("custom");
                if mode != "hidden" {
                    patch["toolCallExpansionDefaults"]["thinking"] = json!(mode);
                    patch["thinkingBlocksExpansion"] = json!(mode);
                }
            }
            Self::Tool(target) => {
                if !atomic {
                    materialize_legacy_custom_defaults(patch, saved, preset, Some(target));
                }
                patch["toolCallExpansionDefaults"]["preset"] = json!("custom");
                patch["toolCallExpansionDefaults"]["tools"][target] = json!(mode);
                if target == "other" && mode != "hidden" {
                    patch["toolOutputExpansion"] = json!(mode);
                }
            }
            _ => patch[self.key()] = json!(mode),
        }
    }

    pub(super) fn confirmed(self, mode: &str, settings: &Value) -> bool {
        if !settings.is_object() {
            return false;
        }
        match self {
            Self::ThinkingVisible | Self::UsageVisible => {
                settings[self.key()] == (mode == "visible")
            }
            Self::ThinkingDefault => {
                settings["toolCallExpansionDefaults"]["preset"] == "custom"
                    && expansion(&settings["toolCallExpansionDefaults"]["thinking"]) == Some(mode)
                    && expansion(&settings[self.key()]) == Some(mode)
            }
            Self::Usage => {
                if mode == "hidden" {
                    settings["showUsageMetrics"] == false
                } else {
                    settings["showUsageMetrics"] == true
                        && expansion(&settings["usageMetricsExpansion"]) == Some(mode)
                }
            }
            Self::Thinking => {
                if settings["toolCallExpansionDefaults"]["preset"] != "custom" {
                    return false;
                }
                if mode == "hidden" {
                    settings["showThinkingBlocks"] == false
                } else {
                    settings["showThinkingBlocks"] == true
                        && expansion(&settings["toolCallExpansionDefaults"]["thinking"])
                            == Some(mode)
                        && expansion(&settings["thinkingBlocksExpansion"]) == Some(mode)
                }
            }
            Self::Tool(id) => {
                settings["toolCallExpansionDefaults"]["preset"] == "custom"
                    && visibility(&settings["toolCallExpansionDefaults"]["tools"][id]) == Some(mode)
                    && (id != "other"
                        || mode == "hidden"
                        || expansion(&settings["toolOutputExpansion"]) == Some(mode))
            }
            _ => visibility(&settings[self.key()]) == Some(mode),
        }
    }
}

fn materialize_legacy_custom_defaults(
    patch: &mut Value,
    saved: &Value,
    preset: &str,
    target_tool: Option<&str>,
) {
    let switching_to_custom = raw_preset(saved) != Some("custom");
    let hiding_other_on_custom = !switching_to_custom && target_tool == Some("other");
    if switching_to_custom {
        if visibility(&saved["toolGroupVisibility"]).is_none()
            && patch.get("toolGroupVisibility").is_none()
            && groups_default(preset) != groups_default("custom")
        {
            patch["toolGroupVisibility"] = json!(groups_default(preset));
        }
        if expansion(&saved["usageMetricsExpansion"]).is_none()
            && patch.get("usageMetricsExpansion").is_none()
            && usage_default(preset) != usage_default("custom")
        {
            patch["usageMetricsExpansion"] = json!(usage_default(preset));
        }
        if expansion(&saved["toolCallExpansionDefaults"]["thinking"]).is_none()
            && patch["toolCallExpansionDefaults"].get("thinking").is_none()
        {
            patch["toolCallExpansionDefaults"]["thinking"] = json!(thinking(saved));
        }
    }
    if switching_to_custom || hiding_other_on_custom {
        for &tool in TOOLS {
            if Some(tool) == target_tool
                || patch["toolCallExpansionDefaults"]["tools"]
                    .get(tool)
                    .is_some()
                || visibility(&saved["toolCallExpansionDefaults"]["tools"][tool]).is_some()
            {
                continue;
            }
            patch["toolCallExpansionDefaults"]["tools"][tool] = json!(Row::Tool(tool).mode(saved));
        }
    }
}

fn visibility(value: &Value) -> Option<&'static str> {
    match value.as_str()? {
        "hidden" => Some("hidden"),
        "collapsed" => Some("collapsed"),
        "expanded" => Some("expanded"),
        _ => None,
    }
}

fn expansion(value: &Value) -> Option<&'static str> {
    visibility(value).filter(|mode| *mode != "hidden")
}

fn thinking(settings: &Value) -> &'static str {
    expansion(&settings["toolCallExpansionDefaults"]["thinking"])
        .or_else(|| expansion(&settings["thinkingBlocksExpansion"]))
        .unwrap_or("collapsed")
}

fn groups_default(preset: &str) -> &'static str {
    if preset == "everything" {
        "expanded"
    } else {
        "collapsed"
    }
}

pub(super) fn usage_default(preset: &str) -> &'static str {
    if matches!(preset, "everything" | "custom" | "detailed") {
        "expanded"
    } else {
        "collapsed"
    }
}

pub(super) fn usage_expansion(settings: &Value) -> &'static str {
    expansion(&settings["usageMetricsExpansion"])
        .unwrap_or_else(|| usage_default(saved_preset(settings)))
}

fn raw_preset(settings: &Value) -> Option<&str> {
    settings["toolCallExpansionDefaults"]["preset"].as_str()
}

pub(super) fn saved_preset(settings: &Value) -> &'static str {
    let name = raw_preset(settings).unwrap_or_default();
    match name {
        "custom" | "detailed" => "custom",
        _ => PRESETS
            .into_iter()
            .find(|preset| *preset == name)
            .unwrap_or("balanced"),
    }
}

fn tool_default(preset: &str, tool: &str) -> &'static str {
    match preset {
        "nothing" => "hidden",
        "everything" => "expanded",
        "balanced"
            if matches!(
                tool,
                "bash" | "write" | "edit" | "patch" | "task" | "execute" | "question"
            ) =>
        {
            "expanded"
        }
        _ => "collapsed",
    }
}

fn tools(mode: impl Fn(&'static str) -> &'static str) -> Value {
    Value::Object(
        TOOLS
            .iter()
            .map(|&id| (id.to_owned(), json!(mode(id))))
            .collect(),
    )
}

fn timeline_keys() -> impl Iterator<Item = &'static str> {
    Row::all().filter_map(Row::timeline_key)
}

fn timeline_map(value: impl Fn(&'static str) -> bool) -> Value {
    Value::Object(
        timeline_keys()
            .map(|key| (key.to_owned(), json!(value(key))))
            .collect(),
    )
}

pub(crate) const TIMELINE_ALL_VISIBLE_MASK: u32 = (1u32 << (2 + TOOLS.len())) - 1;

fn timeline_key_bit(key: &str) -> u32 {
    match key {
        "thinking" => 1 << 0,
        "system" => 1 << 1,
        _ => TOOLS
            .iter()
            .position(|&id| id == key)
            .map_or(0, |idx| 1 << (2 + idx)),
    }
}

pub(crate) fn timeline_mask(filters: &Value) -> u32 {
    if !filters.is_object() {
        return TIMELINE_ALL_VISIBLE_MASK;
    }
    timeline_keys().enumerate().fold(0u32, |mask, (idx, key)| {
        if timeline_visible_in(filters, key) {
            mask | (1 << idx)
        } else {
            mask
        }
    })
}

pub(crate) fn timeline_mask_visible(mask: u32, key: &str) -> bool {
    let bit = timeline_key_bit(key);
    bit == 0 || (mask & bit) != 0
}

pub(crate) fn timeline_visible(settings: &Value, key: &str) -> bool {
    timeline_visible_in(&settings["timelineVisibility"], key)
}

fn timeline_visible_in(filters: &Value, key: &str) -> bool {
    filters[key].as_bool().unwrap_or(true)
}

pub(crate) fn timeline_filters(settings: &Value) -> &Value {
    &settings["timelineVisibility"]
}

#[cfg(test)]
pub(crate) fn timeline_all_visible(filters: &Value) -> bool {
    timeline_mask(filters) == TIMELINE_ALL_VISIBLE_MASK
}

pub(super) fn patch(preset: &str) -> Value {
    let all = preset == "everything";
    let expansion = groups_default(preset);
    json!({
        "toolGroupVisibility": expansion,
        "systemMessagesVisibility": if all { "expanded" } else { "hidden" },
        "showThinkingBlocks": all,
        "diagnosticsExpansion": match preset { "nothing" => "hidden", "minimal" => "collapsed", _ => "expanded" },
        "toolInputsVisibility": match preset { "nothing" | "minimal" => "hidden", "balanced" => "collapsed", _ => "expanded" },
        "showUsageMetrics": all,
        "usageMetricsExpansion": expansion,
        "toolCallExpansionDefaults": { "preset":preset, "thinking":expansion, "tools":tools(|id| tool_default(preset, id)) },
        "thinkingBlocksExpansion": expansion,
        "toolOutputExpansion": expansion,
        "timelineVisibility": timeline_map(|_| true),
    })
}

pub(super) fn custom_snapshot(settings: &Value) -> Value {
    let thinking_exp = thinking(settings);
    let tool_output_exp = expansion(&settings["toolOutputExpansion"]).unwrap_or_else(|| {
        if Row::Tool("other").mode(settings) == "expanded" {
            "expanded"
        } else {
            "collapsed"
        }
    });
    json!({
        "showThinkingBlocks": Row::Thinking.mode(settings) != "hidden",
        "thinkingBlocksExpansion": thinking_exp,
        "toolCallExpansionDefaults": {
            "preset": "custom",
            "thinking": thinking_exp,
            "tools": tools(|id| Row::Tool(id).mode(settings)),
        },
        "toolOutputExpansion": tool_output_exp,
        "diagnosticsExpansion": Row::Diagnostics.mode(settings),
        "systemMessagesVisibility": Row::System.mode(settings),
        "toolGroupVisibility": Row::Groups.mode(settings),
        "toolInputsVisibility": Row::Inputs.mode(settings),
        "showUsageMetrics": Row::Usage.mode(settings) != "hidden",
        "usageMetricsExpansion": usage_expansion(settings),
        "timelineVisibility": timeline_map(|key| timeline_visible(settings, key)),
    })
}

pub(super) fn patch_for(preset: &str, saved: &Value) -> Value {
    let replaced_custom = selected(saved) == "custom";
    if preset == "custom" {
        if replaced_custom {
            return json!({});
        }
        return saved
            .get("transcriptCustomPreset")
            .filter(|v| v.is_object())
            .map(custom_snapshot)
            .unwrap_or_else(|| json!({}));
    }
    let mut out = patch(preset);
    if replaced_custom && let Some(map) = out.as_object_mut() {
        map.insert("transcriptCustomPreset".into(), custom_snapshot(saved));
    }
    out
}

pub(super) fn confirmed(expected: &Value, actual: &Value) -> bool {
    expected.as_object().map_or_else(
        || expected == actual,
        |fields| {
            fields
                .iter()
                .all(|(key, value)| confirmed(value, &actual[key]))
        },
    )
}

pub(super) fn selected(settings: &Value) -> &'static str {
    let preset = saved_preset(settings);
    if preset != "custom"
        && matches_named_details(preset, |row| row.mode(settings), usage_expansion(settings))
        && timeline_mask(&settings["timelineVisibility"]) == TIMELINE_ALL_VISIBLE_MASK
    {
        preset
    } else {
        "custom"
    }
}

pub(super) fn matches_named_details(
    preset: &str,
    mode: impl Fn(Row) -> &'static str,
    usage_expansion: &'static str,
) -> bool {
    Row::all().all(|row| mode(row) == row.preset_mode(preset))
        && usage_expansion == usage_default(preset)
}

#[cfg(test)]
mod tests;
