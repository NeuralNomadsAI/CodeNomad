//! Native accessible radio and checkbox controls for interruption question forms.
mod buttons;
mod clamp;
mod contrast;
mod fields;
mod options;
#[cfg(test)]
#[path = "../form_controls_tests.rs"]
mod tests;
mod text_edit;

pub use buttons::{
    actions_row, clear_choice_button, form_actions_row, primary_button, primary_button_tx,
};
pub use clamp::{MAX_FORM_EDITOR_UTF16, clamp_form_text_edit, clamp_text_edit_utf16};
pub use fields::{
    FORM_FOCUS_ANCHOR, field_container, field_description, field_error, field_heading, form_error,
    form_header, form_title, question_prompt,
};
pub use options::{
    OPTION_DESCRIPTION_INITIAL_CHARS, OPTION_DESCRIPTION_REVEAL_STEP, checkbox_group,
    checkbox_option, option_description_window, radio_group, radio_option,
};
pub use text_edit::{bounded_textarea, form_text_input, form_textarea};

#[cfg(test)]
use crate::{TextRole, layout, tokens};
#[cfg(test)]
use contrast::{
    checked_checkbox_colors, composite_linear, composite_over, effective_backgrounds, srgb_decode,
    worst_contrast,
};
#[cfg(test)]
use rune::{Color, El, col};

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|s| !s.is_empty())
}
