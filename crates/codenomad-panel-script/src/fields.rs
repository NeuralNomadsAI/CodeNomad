//! Text field state shared between running panel scripts and host application state.

use std::{cell::RefCell, collections::HashMap, rc::Rc};

/// The text fields (`ui.field`) of a window's panels, held in the application's state: rune
/// binds a field to a `TextEdit` there. Keyed by panel and field key.
#[derive(Default)]
pub struct Fields(pub(crate) HashMap<(String, String), Field>);

impl Fields {
    pub(crate) fn field(&mut self, panel: &str, key: &str, given: &str) -> &mut Field {
        let field = self
            .0
            .entry((panel.to_owned(), key.to_owned()))
            .or_insert_with(|| Field::new(given));
        field.give(given);
        field
    }

    /// Keeps only the fields of the panels still running.
    pub fn keep(&mut self, running: impl Fn(&str) -> bool) {
        self.0.retain(|(panel, _), _| running(panel));
    }
}

#[derive(Clone, PartialEq)]
pub(crate) struct Field {
    /// The last `value` the script gave.
    pub(crate) given: String,
    pub(crate) edit: rune::TextEdit,
}

impl Field {
    pub(crate) fn new(given: &str) -> Self {
        Field {
            given: given.to_owned(),
            edit: rune::TextEdit::new(given),
        }
    }

    /// A new `value` from the script replaces the text, unless it is the text already typed:
    /// echoing an edit back keeps the caret and the undo history.
    pub(crate) fn give(&mut self, given: &str) {
        if self.given != given {
            if self.edit.text != given {
                let focused = self.edit.focused;
                self.edit = rune::TextEdit::new(given);
                self.edit.focused = focused;
            }
            self.given = given.to_owned();
        }
    }
}

/// What a panel's last render showed of each field, by key: a render cannot read the state.
pub(crate) type Shown = Rc<RefCell<HashMap<String, Field>>>;
