#[path = "../../src/strings.rs"]
mod strings;
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
pub fn ui_locale() -> String {
    strings::locale().to_owned()
}
