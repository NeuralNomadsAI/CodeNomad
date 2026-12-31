use super::{Target, at, menu_model, parts};
use crate::{
    State,
    chat::{message_actions, tools},
    screen,
    strings::t,
};
use rune::{El, Tx};
use rune_theme_codenomad::{
    action_menu::{self, Item},
    icons, markdown, transcript,
};
use std::rc::Rc;

pub(in crate::chat) fn touch_input(s: &State, touch: bool) -> bool {
    let _ = s;
    #[cfg(test)]
    if s.shell.touch_override {
        return true;
    }
    touch || cfg!(any(mobile, target_os = "ios"))
}

pub(super) fn touch_actions(s: &State) -> bool {
    touch_input(s, s.shell.touch())
}

pub(in crate::chat) fn part_menu_open(s: &State, key: &str) -> bool {
    matches!(&s.transcript_display.messages.open_menu, Some(Target::Part(id)) if id == key)
}

/// Build either inline controls or the menu from the same scoped callbacks.
pub(in crate::chat) struct PartActions<'a> {
    key: &'a str,
    overflow: bool,
    touch_only: bool,
    busy: Option<&'static str>,
    single_copy: Option<El>,
    buttons: Vec<El>,
    items: Vec<Rc<Item<State>>>,
}

impl<'a> PartActions<'a> {
    pub(in crate::chat) fn new(s: &State, key: &'a str, touch: bool) -> Self {
        Self {
            key,
            overflow: tools::reveal_header_actions_global(s, touch),
            touch_only: touch_input(s, touch),
            busy: None,
            single_copy: None,
            buttons: Vec::new(),
            items: Vec::new(),
        }
    }

    pub(in crate::chat) fn add<F: Fn(&mut State, &mut Tx) + 'static>(
        &mut self,
        id: &str,
        label: &str,
        disabled: bool,
        press: F,
        inline: impl FnOnce(&str, F) -> El,
    ) {
        if self.overflow {
            self.item(id, label, disabled, press);
        } else {
            self.buttons.push(inline(label, press));
        }
    }

    fn item(
        &mut self,
        id: &str,
        label: &str,
        disabled: bool,
        press: impl Fn(&mut State, &mut Tx) + 'static,
    ) {
        let mut item = Item::new(id, label, press);
        item.disabled = disabled;
        item.icon = Some(match id {
            "copy" => Rc::new(|| action_menu::item_icon(&icons::COPY)),
            "delete" => Rc::new(|| action_menu::item_icon(&icons::TRASH)),
            "goto" => Rc::new(|| action_menu::item_icon(&icons::EXTERNAL_LINK)),
            "arguments" => Rc::new(transcript::arguments_menu_icon),
            _ => Rc::new(|| action_menu::item_icon(&icons::LOG_IN)),
        });
        self.items.push(Rc::new(item));
    }

    fn simple<F: Fn(&mut State) + 'static>(
        &mut self,
        id: &str,
        label: &str,
        disabled: bool,
        press: F,
        inline: impl FnOnce(&str, F) -> El,
    ) {
        if self.overflow {
            self.item(id, label, disabled, move |s, _| press(s));
        } else {
            self.buttons.push(inline(label, press));
        }
    }

    pub(in crate::chat) fn arguments(
        &mut self,
        key: String,
        open: Option<bool>,
        press: impl Fn(&mut State) + 'static,
    ) {
        let label = t(if open == Some(true) {
            "toolCall.header.hideInputTitle"
        } else {
            "toolCall.header.showInputTitle"
        });
        self.simple("arguments", label, false, press, |label, press| {
            transcript::arguments_button(label, open, press).key(key)
        });
    }

    pub(in crate::chat) fn output(
        &mut self,
        key: String,
        label: &str,
        press: impl Fn(&mut State, &mut Tx) + 'static,
    ) {
        let press = Rc::new(press);
        if self.overflow {
            if !self.touch_only && self.items.is_empty() {
                let inline_press = Rc::clone(&press);
                self.single_copy =
                    Some(markdown::copy_button(label, move |s, tx| inline_press(s, tx)).key(key));
            }
            self.item("copy", label, false, move |s, tx| press(s, tx));
        } else {
            self.buttons
                .push(markdown::copy_button(label, move |s, tx| press(s, tx)).key(key));
        }
    }

    pub(in crate::chat) fn copy(
        &mut self,
        key: String,
        label: &str,
        press: impl Fn(&mut State, &mut Tx) + 'static,
    ) {
        let press = Rc::new(press);
        if self.overflow {
            if !self.touch_only && self.items.is_empty() {
                let inline_press = Rc::clone(&press);
                self.single_copy =
                    Some(transcript::copy_action(label, move |s, tx| inline_press(s, tx)).key(key));
            }
            self.item("copy", label, false, move |s, tx| press(s, tx));
        } else {
            self.buttons
                .push(transcript::copy_action(label, move |s, tx| press(s, tx)).key(key));
        }
    }

    pub(in crate::chat) fn delete(
        &mut self,
        s: &State,
        key: String,
        deleting: bool,
        targets: Vec<message_actions::PartTarget>,
    ) {
        let focus = if self.overflow {
            format!("part-actions-{}:trigger", self.key)
        } else {
            key.clone()
        };
        if deleting {
            self.busy = Some("messagePart.actions.deleting");
        }
        let label = t(if deleting {
            "messagePart.actions.deleting"
        } else {
            "messagePart.actions.delete"
        });
        let disabled = !message_actions::can_delete_parts(s);
        let press = screen::action(&s.input_scope, move |s| {
            message_actions::delete_parts_with_focus(s, Some(focus.clone()), targets.clone());
        });
        self.simple(
            "delete",
            label,
            disabled || deleting,
            press,
            |label, press| transcript::delete_button(label, disabled, deleting, press).key(key),
        );
    }

    pub(in crate::chat) fn finish(self, s: &State) -> Vec<El> {
        if self.items.is_empty() {
            return self.buttons;
        }
        if self.items.len() == 1
            && let Some(btn) = self.single_copy
        {
            return vec![btn];
        }
        let target = Target::Part(self.key.to_owned());
        let menu = menu_model(s, target.clone(), self.items);
        let (trigger, surface) = parts(s, (menu, self.busy), self.touch_only);
        let Some(surface) = surface else {
            return vec![trigger];
        };
        let trigger = trigger.on_unmount(screen::action_tx(&s.input_scope, move |s, tx| {
            if s.transcript_display.messages.open_menu.as_ref() == Some(&target) {
                action_menu::clear(s, at, &target.key(), tx);
                s.transcript_display.messages.open_menu = None;
                s.revision += 1;
            }
        }));
        vec![transcript::part_menu(trigger, surface)]
    }
}
