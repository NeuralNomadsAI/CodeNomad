use super::commands::{Category, CommandItem};
use crate::{
    State,
    settings::quick_preferences::QuickPreference,
    strings::{locale, t},
};
use rune_theme_codenomad::catalogue;
use std::borrow::Cow;

use QuickPreference::{
    AutoCleanup, Diagnostics, SplitDiff, Thinking, ThinkingView, ToolInputs, ToolOutputs,
    UnifiedDiff, Usage,
};

// Solid's getBehaviorCommands registers these in this order; their shortcuts are initially unbound.
const COMMANDS: [(QuickPreference, &str); 9] = [
    (Thinking, "thinkingBlocks"),
    (ThinkingView, "thinkingBlocksDefault"),
    (SplitDiff, "diffViewSplit"),
    (UnifiedDiff, "diffViewUnified"),
    (ToolOutputs, "toolOutputsDefault"),
    (Diagnostics, "diagnosticsDefault"),
    (ToolInputs, "toolInputsVisibility"),
    (Usage, "tokenUsageDisplay"),
    (AutoCleanup, "autoCleanupBlankSessions"),
];

pub(super) fn collect(s: &State) -> impl Iterator<Item = CommandItem> + '_ {
    COMMANDS.into_iter().map(|(preference, key)| {
        let id = preference.shortcut_id();
        let (mode, enabled) = preference.display(s);
        let label_key = format!("commands.{key}.label");
        let label = match preference {
            Thinking => Cow::Borrowed(t(if mode == "visible" {
                "commands.thinkingBlocks.label.hide"
            } else {
                "commands.thinkingBlocks.label.show"
            })),
            SplitDiff | UnifiedDiff => {
                let label = t(&label_key);
                if matches!(
                    (preference, mode),
                    (SplitDiff, "split") | (UnifiedDiff, "unified")
                ) {
                    Cow::Owned(format!("✓ {label}"))
                } else {
                    Cow::Borrowed(label)
                }
            }
            _ => Cow::Owned(catalogue::format(
                locale(),
                &label_key,
                &[("state", t(&format!("commands.common.{mode}")))],
            )),
        };
        let keywords = t(&format!("commands.{key}.keywords"));
        CommandItem {
            id,
            label,
            description: Some(Cow::Borrowed(t(&format!("commands.{key}.description")))),
            keywords: if matches!(preference, Thinking | ThinkingView) {
                Cow::Owned(format!("/thinking,{keywords}"))
            } else {
                Cow::Borrowed(keywords)
            },
            context: None,
            category: Category::System,
            shortcut_id: Some(id),
            disabled: !enabled,
            exact_match: false,
        }
    })
}

pub(in crate::shell) fn matching_shortcut(
    s: &State,
    matches: impl Fn(&str) -> bool,
) -> Option<QuickPreference> {
    COMMANDS.into_iter().find_map(|(preference, _)| {
        (matches(preference.shortcut_id()) && preference.display(s).1).then_some(preference)
    })
}

pub(in crate::shell) fn execute(s: &State, id: &str) {
    if let Some((preference, _)) = COMMANDS
        .iter()
        .find(|(preference, _)| preference.shortcut_id() == id)
    {
        preference.apply(s);
    }
}
