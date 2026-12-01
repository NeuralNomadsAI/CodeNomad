use super::{TranscriptRow as Row, advanced::Toggle, preferences::behavior::GeneralToggle};
use crate::State;

#[derive(Clone, Copy)]
pub(crate) enum QuickPreference {
    Thinking,
    ThinkingView,
    SplitDiff,
    UnifiedDiff,
    ToolOutputs,
    Diagnostics,
    ToolInputs,
    Usage,
    AutoCleanup,
}

impl QuickPreference {
    fn row(self) -> Option<Row> {
        Some(match self {
            Self::Thinking => Row::ThinkingVisible,
            Self::ThinkingView => Row::ThinkingDefault,
            Self::ToolOutputs => Row::Tool("other"),
            Self::Diagnostics => Row::Diagnostics,
            Self::ToolInputs => Row::Inputs,
            Self::Usage => Row::UsageVisible,
            Self::SplitDiff | Self::UnifiedDiff | Self::AutoCleanup => return None,
        })
    }

    pub(crate) fn display(self, s: &State) -> (&'static str, bool) {
        let prefs = s.settings.shared.borrow();
        let (mode, busy) = match self {
            Self::SplitDiff | Self::UnifiedDiff => (
                if prefs.general_toggle(GeneralToggle::DiffViewMode) != Some(false) {
                    "split"
                } else {
                    "unified"
                },
                prefs.general_toggle_pending(GeneralToggle::DiffViewMode),
            ),
            Self::AutoCleanup => (
                if prefs.auto_cleanup_blank_sessions() {
                    "enabled"
                } else {
                    "disabled"
                },
                prefs.advanced_pending(Toggle::EmptySessions),
            ),
            _ => (
                self.row()
                    .map_or("hidden", |row| prefs.transcript_mode(row, true)),
                false,
            ),
        };
        (mode, prefs.transcript_ready() && !busy)
    }

    pub(crate) fn apply(self, s: &State) {
        let (mode, enabled) = self.display(s);
        if !enabled {
            return;
        }
        let mut prefs = s.settings.shared.borrow_mut();
        match self {
            Self::SplitDiff | Self::UnifiedDiff => {
                prefs.set_general_toggle(
                    GeneralToggle::DiffViewMode,
                    matches!(self, Self::SplitDiff),
                );
            }
            Self::AutoCleanup => {
                prefs.set_advanced_toggle(Toggle::EmptySessions, mode != "enabled")
            }
            _ => {
                let next = match self {
                    Self::Thinking | Self::Usage if mode == "hidden" => "visible",
                    Self::Thinking | Self::Usage => "hidden",
                    Self::ThinkingView if mode == "expanded" => "collapsed",
                    Self::ThinkingView => "expanded",
                    _ => match mode {
                        "hidden" => "collapsed",
                        "collapsed" => "expanded",
                        _ => "hidden",
                    },
                };
                prefs.set_transcript(self.row(), next);
            }
        }
    }
}

pub(crate) fn set_tool_diff_mode(s: &State, split: bool) -> bool {
    let mut prefs = s.settings.shared.borrow_mut();
    let owned =
        prefs.backend.is_some() && prefs.general_toggle(GeneralToggle::DiffViewMode).is_some();
    if owned && prefs.transcript_ready() {
        prefs.set_general_toggle(GeneralToggle::DiffViewMode, split);
    }
    owned
}
