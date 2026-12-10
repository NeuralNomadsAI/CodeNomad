//! Preferences geometry follows settings-screen.css and the native Preferences bounds.
mod actions;
#[cfg(target_os = "windows")]
pub mod caption;
mod choices;
mod disclosure;
pub(crate) mod icons;
mod language_picker;
mod navigation;
pub mod palette;
pub mod picker;
mod providers;
pub mod qr;
mod remote;
mod rows;
mod sections;
mod shell;
pub mod stats;
mod tables;
#[cfg(test)]
mod tests;

pub use actions::{
    ActionIcon, icon_label_action, primary_action, primary_action_icon, primary_action_tx,
    secondary_action, secondary_action_icon, secondary_action_icon_tx, secondary_action_tx,
    text_link_button,
};
use choices::{LANGUAGE_PICKER_WIDTH, table_width};
pub use choices::{
    build_picker, build_stacked_picker, committing_segments, full_picker, language_picker,
    palette_picker, picker, preset_buttons, preset_columns, segments, stepping_picker,
    table_picker, theme_segments, transcript_popup, transcript_preset_picker, wide_options_picker,
    wide_picker, wide_stepping_picker,
};
pub use disclosure::{
    disclosure, disclosure_with_badges, disclosure_with_meta, profile_entry_row, profile_tag,
};
pub use language_picker::{build_language_picker, build_language_picker_in};
#[cfg(target_os = "windows")]
use navigation::header_icon_button;
pub use navigation::{compact_bar, compact_bar_in, nav};
pub use picker::{SettingsPicker, SettingsSelect};
pub use providers::{
    account_env_badge, account_picker_row, model_visibility_header, model_visibility_list,
    model_visibility_row, model_visibility_toolbar, provider_card_header, tool_icon_button,
};
pub use remote::{
    refresh_icon_button, remote_address_card, remote_address_disclosure_toggle, remote_card_header,
    remote_device_card, remote_direct_pairing_row, remote_header, remote_status_card,
    remote_summary_row, server_action_icon_button, server_row, server_scope_badge,
};
pub(crate) use rows::setting_label_style;
use rows::stacked_row;
pub use rows::{
    CONNECTIVITY_CARD_ICON, INFO_CARD_ICON, card, card_header, card_header_control, card_title,
    card_title_with_icon, divided_rows, end_aligned_actions, field_row, framed_panel, info_row,
    info_row_plain, input_action_row, input_with_actions, integration_catalog_row, label_with_info,
    language_row, note_box, picker_row, setting_row, setting_row_with_info, setting_status_title,
    text_field, tracked_text_field, trailing_action_row,
};
pub use sections::{
    binary_list, binary_row_item, code_editor, color_scheme, config_files_toolbar,
    contrast_controls, memory_badge, memory_tidy_group, memory_toolbar, startup_state_card,
    startup_state_card_with_profiles,
};
use shell::legacy_scale;
#[cfg(not(target_arch = "wasm32"))]
pub use shell::placed_window;
pub(crate) use shell::settings_kit;
#[cfg(target_os = "windows")]
pub use shell::with_caption;
pub use shell::{
    NARROW_BREAKPOINT, STACK_BREAKPOINT, WINDOW_MIN, WINDOW_SIZE, authentication_dialog,
    authentication_dialog_with_dismiss, embedded_narrow_frame, embedded_section, frame, heading,
    heading_with_icon, is_legacy_stacked, is_narrow, is_stacked, log_block, modal_dialog,
    narrow_frame, narrow_pane, pane, render, save_warning_spec, spec, stacked_controls,
    with_legacy_scale, with_stacked,
};
pub use tables::{
    checkbox_table_header_with_info, checkbox_table_row, setting_table_frame, setting_table_header,
    setting_table_row_with_icon, shortcut_row,
};

fn blend(fg: rune::Color, bg: rune::Color, weight: f32) -> rune::Color {
    crate::palettes::mix_oklab_color(fg, weight, bg)
}
