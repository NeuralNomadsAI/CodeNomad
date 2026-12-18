use crate::State;
use rune::El;

pub(crate) const HOVER_SESSION_LIST: u8 = 1 << 0;
pub(crate) const HOVER_RIGHT_PANEL: u8 = 1 << 1;
pub(crate) const HOVER_COMPOSER: u8 = 1 << 2;
pub(crate) const HOVER_TIMELINE: u8 = 1 << 3;
pub(crate) const HOVER_SEARCH_BODY: u8 = 1 << 4;
pub(crate) const HOVER_MODEL_LIST: u8 = 1 << 5;
pub(crate) const HOVER_PENDING_FIELDS: u8 = 1 << 6;
pub(crate) const HOVER_SESSION_STACK: u8 = 1 << 7;

pub(crate) fn track_other_scroller_hover(el: El, bit: u8) -> El {
    el.on_hover_change(move |s: &mut State, hovered, tx| {
        if hovered {
            s.tool_diff_preferences.hovered_other_scrollers |= bit;
        } else {
            s.tool_diff_preferences.hovered_other_scrollers &= !bit;
        }
        tx.live_only();
    })
}
