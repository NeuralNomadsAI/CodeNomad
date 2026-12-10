//! Settings picker adapter over the shared [`crate::select::Select`] primitive.

use crate::select::Select;
use rune::El;

pub type SettingsSelect = Select;

pub trait SettingsPicker {
    fn build_picker_el(self, fill_stacked: bool, layers: &mut Vec<El>) -> El;
}

impl SettingsPicker for Select {
    fn build_picker_el(self, fill_stacked: bool, layers: &mut Vec<El>) -> El {
        let control = if fill_stacked { self.fill() } else { self };
        control.build(layers)
    }
}
