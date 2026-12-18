//! Composer container, single-row context footer, and icon action buttons matching Solid PromptInput.
#[path = "composer_aside.rs"]
pub mod aside;
mod container;
mod footer;
pub mod icons;
#[path = "composer_model_picker.rs"]
pub mod model_picker;
#[path = "composer_prompt_picker.rs"]
pub mod prompt_picker;
mod voice;
mod worktree;

type Action<S> = std::rc::Rc<dyn Fn(&mut S, &mut rune::Tx)>;

pub use container::{
    attachments_bar, attachments_section, chip_actions, container_base, dictation_recovery_banner,
    dismissible_notice_slot, editor_slot_focusable, expand_icon_button, notice_action_slot,
    notice_slot, resize_handle,
};
pub(crate) use footer::bar_height;
pub use footer::{
    COMPACT_PADDING_BREAKPOINT, PREFIX_HIDE_BREAKPOINT, Selector, context_divider, context_row,
    footer_bar, more_trigger, scroll_corner, selector_trigger, selector_trigger_with_keys,
    send_button, stop_button, trailing_actions,
};
pub use voice::{VoiceButtonAction, VoiceButtonState, VoiceHoldEvent, VoiceHoldKey, voice_button};
pub use worktree::{
    WORKTREE_CREATE, WORKTREE_MENU, WORKTREE_TRIGGER, WorktreeBarContext, in_worktree_bar,
    with_worktree_bar,
};
pub(crate) use worktree::{worktree_bar_context, worktree_bar_trigger};

#[cfg(test)]
#[path = "composer_tests.rs"]
mod tests;
