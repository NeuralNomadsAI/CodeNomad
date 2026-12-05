//! Centered settings combobox picker matching Solid `native-select.css`.
use crate::{
    layout::{self, Layout},
    tokens,
};
use rune::{El, Key, Mods, TextStyle, Tx, col, el, row, text};
use rune_kit::{Placement, Select, SelectAppearance};
use std::rc::Rc;

type ToggleFn = Box<dyn Fn(El) -> El>;
type CloseFn = Box<dyn Fn(El) -> El>;
type ChooseFn = Box<dyn Fn(usize, String) -> Box<dyn Fn(El) -> El>>;
type StepFn = Box<dyn Fn(El, Vec<(String, bool)>, Option<usize>, Option<String>) -> El>;

pub trait SettingsPicker {
    fn build_picker_el(self, fill_stacked: bool, layers: &mut Vec<El>) -> El;
}

impl SettingsPicker for Select {
    fn build_picker_el(self, fill_stacked: bool, layers: &mut Vec<El>) -> El {
        let dark = layout::dark();
        let t = tokens(dark);
        let mut kit = super::settings_kit(dark);
        kit.c.bg_base = t.color("surface-control");
        kit.c.layer_01 = t.color("surface-overlay");
        kit.elevation = kit.elevation.with_input(vec![rune::Shadow {
            inset: true,
            spread: 1.0,
            color: t.color("border-base"),
            ..Default::default()
        }]);
        let control = if fill_stacked { self.fill() } else { self };
        control
            .appearance(SelectAppearance::Field)
            .build(&kit, layers)
    }
}

pub struct SettingsSelect {
    key: String,
    label: Option<String>,
    placeholder: String,
    options: Vec<(String, bool)>,
    current: Option<String>,
    selected_index: Option<usize>,
    width: f32,
    height: f32,
    centered: bool,
    fill: bool,
    open: bool,
    disabled: bool,
    step_closed: bool,
    anchor_bounds: Option<String>,
    toggle: Option<ToggleFn>,
    toggle_key: Option<Box<dyn Fn(El, Option<String>) -> El>>,
    close_modal: Option<CloseFn>,
    close_esc: Option<Box<dyn Fn(El, String, Vec<String>) -> El>>,
    choose: Option<ChooseFn>,
    step_key: Option<StepFn>,
}

impl SettingsSelect {
    pub fn new(key: &str, options: &[&str]) -> Self {
        Self {
            key: key.to_owned(),
            label: None,
            placeholder: String::new(),
            options: options.iter().map(|&o| (o.to_owned(), false)).collect(),
            current: None,
            selected_index: None,
            width: 196.0,
            height: 30.0,
            centered: false,
            fill: false,
            open: false,
            disabled: false,
            step_closed: false,
            anchor_bounds: None,
            toggle: None,
            toggle_key: None,
            close_modal: None,
            close_esc: None,
            choose: None,
            step_key: None,
        }
    }

    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn anchor_bounds(mut self, bounds: Option<&str>) -> Self {
        self.anchor_bounds = bounds.map(str::to_owned);
        self
    }

    pub fn hint(mut self, placeholder: impl Into<String>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    pub fn fill(mut self) -> Self {
        self.fill = true;
        self
    }

    pub fn current(mut self, current: Option<&str>) -> Self {
        self.current = current.map(str::to_owned);
        self
    }

    pub fn selected_index(mut self, index: Option<usize>) -> Self {
        self.selected_index = index;
        if let Some(label) = index
            .and_then(|idx| self.options.get(idx))
            .map(|(label, _)| label.clone())
        {
            self.current = Some(label);
        }
        self
    }

    pub fn height(mut self, height: f32) -> Self {
        self.height = height;
        self
    }

    pub fn align_start(mut self) -> Self {
        self.centered = false;
        self
    }

    pub fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn step_closed(mut self, step_closed: bool) -> Self {
        self.step_closed = step_closed;
        self
    }

    pub fn disabled_options(mut self, flags: &[bool]) -> Self {
        for (entry, &flag) in self.options.iter_mut().zip(flags.iter()) {
            entry.1 = flag;
        }
        self
    }

    pub fn on_toggle<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        let f = Rc::new(f);
        let click = f.clone();
        self.toggle = Some(Box::new(move |el| {
            let click = click.clone();
            el.on_press(move |s: &mut S| click(s))
        }));
        self.toggle_key = Some(Box::new(move |el, first| {
            let f = f.clone();
            el.on_key(move |s: &mut S, event, tx| {
                if event.mods.alt
                    && !event.mods.ctrl
                    && !event.mods.cmd
                    && !event.mods.logo
                    && !event.mods.shift
                    && event.key == Key::Down
                {
                    if !tx.key_repeat() {
                        f(s);
                        if let Some(target) = &first {
                            tx.focus(target, true);
                        }
                    }
                    return true;
                }
                if event.mods != Mods::default() {
                    return false;
                }
                match event.key {
                    Key::Enter => {
                        if !tx.key_repeat() {
                            f(s);
                            if let Some(target) = &first {
                                tx.focus(target, true);
                            }
                        }
                        true
                    }
                    Key::Text(ref ch) if ch == " " => {
                        if !tx.key_repeat() {
                            f(s);
                            if let Some(target) = &first {
                                tx.focus(target, true);
                            }
                        }
                        true
                    }
                    _ => false,
                }
            })
        }));
        self
    }

    pub fn on_close<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        let f = Rc::new(f);
        let modal = f.clone();
        self.close_modal = Some(Box::new(move |el| {
            let modal = modal.clone();
            el.modal_tx(true, move |s: &mut S, _| modal(s))
        }));
        self.close_esc = Some(Box::new(move |el, trigger_key, keys| {
            let esc = f.clone();
            el.on_key(move |s: &mut S, event, tx| {
                if event.mods != Mods::default() {
                    return false;
                }
                if event.key == Key::Escape {
                    esc(s);
                    tx.focus(trigger_key.clone(), true);
                    return true;
                }
                if keys.is_empty() {
                    return false;
                }
                let current_idx = tx
                    .focused()
                    .and_then(|focused| keys.iter().position(|k| k == focused));
                let next = match event.key {
                    Key::Down => Some(current_idx.map_or(0, |i| (i + 1) % keys.len())),
                    Key::Up => Some(
                        current_idx.map_or(keys.len() - 1, |i| (i + keys.len() - 1) % keys.len()),
                    ),
                    Key::Home => Some(0),
                    Key::End => Some(keys.len() - 1),
                    _ => None,
                };
                if let Some(index) = next {
                    tx.focus(keys[index].clone(), true);
                    return true;
                }
                false
            })
        }));
        self
    }

    pub fn on_choose<S: 'static>(self, f: impl Fn(&mut S, &str, &mut Tx) + 'static) -> Self {
        self.on_choose_index(move |s, _, label, tx| f(s, label, tx))
    }

    pub fn on_choose_index<S: 'static>(
        mut self,
        f: impl Fn(&mut S, usize, &str, &mut Tx) + 'static,
    ) -> Self {
        let f = Rc::new(f);
        let pick = f.clone();
        self.choose = Some(Box::new(move |index, value| {
            let pick = pick.clone();
            Box::new(move |el| {
                let click = pick.clone();
                let key = pick.clone();
                let click_val = value.clone();
                let key_val = value.clone();
                el.on_press_tx(move |s: &mut S, tx| click(s, index, &click_val, tx))
                    .on_key(move |s: &mut S, event, tx| {
                        if event.mods != Mods::default() {
                            return false;
                        }
                        match event.key {
                            Key::Enter => {
                                if !tx.key_repeat() {
                                    key(s, index, &key_val, tx);
                                }
                                true
                            }
                            Key::Text(ref ch) if ch == " " => {
                                if !tx.key_repeat() {
                                    key(s, index, &key_val, tx);
                                }
                                true
                            }
                            _ => false,
                        }
                    })
            })
        }));
        self.step_key = Some(Box::new(move |el, options, selected_index, current| {
            let step = f.clone();
            el.on_key(move |s: &mut S, event, tx| {
                if event.mods != Mods::default() || tx.key_repeat() {
                    return false;
                }
                let delta = match event.key {
                    Key::Down => 1isize,
                    Key::Up => -1isize,
                    _ => return false,
                };
                let enabled: Vec<(usize, &str)> = options
                    .iter()
                    .enumerate()
                    .filter(|(_, (_, dis))| !*dis)
                    .map(|(i, (label, _))| (i, label.as_str()))
                    .collect();
                if enabled.is_empty() {
                    return true;
                }
                let idx = selected_index
                    .and_then(|sel| enabled.iter().position(|(i, _)| *i == sel))
                    .or_else(|| {
                        current
                            .as_deref()
                            .and_then(|c| enabled.iter().position(|(_, o)| *o == c))
                    });
                let next = match idx {
                    Some(i) => (i as isize + delta).clamp(0, (enabled.len() - 1) as isize) as usize,
                    None if delta > 0 => 0,
                    None => enabled.len() - 1,
                };
                let (next_index, next_label) = enabled[next];
                let unchanged = selected_index.map_or_else(
                    || current.as_deref() == Some(next_label),
                    |sel| sel == next_index,
                );
                if !unchanged {
                    step(s, next_index, next_label, tx);
                }
                true
            })
        }));
        self
    }
}

impl SettingsPicker for SettingsSelect {
    fn build_picker_el(mut self, fill_stacked: bool, layers: &mut Vec<El>) -> El {
        let dark = layout::dark();
        let t = tokens(dark);
        let kit = super::settings_kit(dark);
        let trigger_key = format!("{}-trigger", self.key);
        let name = self.label.unwrap_or_else(|| self.placeholder.clone());
        let open = self.open && !self.disabled;
        let display = self
            .current
            .clone()
            .unwrap_or_else(|| self.placeholder.clone());
        let muted = self.current.is_none() || self.disabled;
        let fill_width = self.fill || fill_stacked;
        let font = TextStyle::new(
            t.number("font-size-base").px(),
            t.number("font-weight-regular").px(),
        )
        .lh(18.0);

        let content_key = format!("{}-content", self.key);
        let mut trigger = row()
            .key(trigger_key.clone())
            .role("combobox")
            .label(name.clone())
            .has_popup(rune::HasPopup::Listbox)
            .controls(content_key.clone())
            .expanded(open)
            .disabled(self.disabled)
            .focusable(!self.disabled)
            .h(self.height)
            .pl(if self.centered { 10.0 } else { 8.0 })
            .pr(10.0)
            .gap(6.0)
            .center_y()
            .fill(t.color("surface-control"))
            .border(1.0, t.color("border-base"))
            .motion(rune::Spring::NONE);
        trigger = if fill_width {
            trigger.full_width().shrink().min_w(0.0)
        } else {
            trigger.w(self.width).max_w(self.width).shrink().min_w(0.0)
        };
        if let Some(val) = &self.current {
            trigger = trigger.a11y_value(val.clone());
        }
        let value_label = text(display)
            .font(font)
            .color(t.color(if muted { "text-muted" } else { "text-primary" }))
            .truncate();
        if self.centered {
            trigger = trigger.child(el().w(12.0).a11y_hidden()).child(
                el().grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .center()
                    .a11y_hidden()
                    .child(value_label),
            );
        } else {
            trigger = trigger.child(
                el().grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .a11y_hidden()
                    .child(value_label),
            );
        }
        trigger = trigger
            .child(crate::disclosure::selector_chevron(open, 12.0).color(t.color("text-muted")));

        let enabled_keys: Vec<String> = self
            .options
            .iter()
            .enumerate()
            .filter(|(_, (_, dis))| !*dis)
            .map(|(i, _)| format!("option{i}"))
            .collect();
        let selected_key = self
            .selected_index
            .and_then(|sel| {
                self.options
                    .get(sel)
                    .filter(|(_, dis)| !*dis)
                    .map(|_| format!("option{sel}"))
            })
            .or_else(|| {
                self.current.as_deref().and_then(|cur| {
                    self.options
                        .iter()
                        .enumerate()
                        .find(|(_, (o, dis))| !*dis && o == cur)
                        .map(|(i, _)| format!("option{i}"))
                })
            })
            .or_else(|| enabled_keys.first().cloned());

        if self.disabled {
            trigger = trigger.opacity(0.55);
        } else {
            trigger = trigger.hover(t.color("surface-hover"));
            if let Some(toggle) = self.toggle.take() {
                trigger = toggle(trigger);
            }
            if let Some(toggle_key) = self.toggle_key.take() {
                trigger = toggle_key(trigger, selected_key);
            }
        }
        let mut root = trigger.focus_ring(2.0, 2.0, kit.c.border_focus);
        // Rune replaces previous `on_key` handlers on the same element; keep a stable parent
        // wrapper on `step_closed` pickers (both open and closed) so `trigger`'s tree path never
        // shifts and `Alt+Down`/`Enter`/`Space` on `trigger` stay intact.
        if self.step_closed {
            let wrap_key = format!("{}-wrap", self.key);
            let wrapper = if fill_width {
                el().key(wrap_key)
                    .full_width()
                    .shrink()
                    .min_w(0.0)
                    .child(root)
            } else {
                el().key(wrap_key)
                    .w(self.width)
                    .max_w(self.width)
                    .shrink()
                    .min_w(0.0)
                    .child(root)
            };
            root = if !self.disabled
                && !open
                && let Some(step) = self.step_key.take()
            {
                step(
                    wrapper,
                    self.options.clone(),
                    self.selected_index,
                    self.current.clone(),
                )
            } else {
                wrapper
            };
        }

        if open {
            let count = self.options.len();
            let mut list = col().key("rows").padding(4.0).items_stretch();
            for (i, (opt, opt_disabled)) in self.options.iter().enumerate() {
                let selected = self.selected_index.map_or_else(
                    || self.current.as_deref() == Some(opt.as_str()),
                    |sel| sel == i,
                );
                let fill = if selected {
                    t.color("menu-item-selected-bg")
                } else {
                    rune::Color::TRANSPARENT
                };
                let mut item = row()
                    .key(format!("option{i}"))
                    .role("option")
                    .label(opt.clone())
                    .position_in_set(i + 1, count)
                    .disabled(*opt_disabled)
                    .focusable(!*opt_disabled)
                    .focus_selected(selected)
                    .full_width()
                    .min_w(0.0)
                    .h(30.0)
                    .pl(10.0)
                    .pr(8.0)
                    .gap(8.0)
                    .center_y()
                    .fill(fill)
                    .child(
                        text(opt.clone())
                            .font(font)
                            .color(t.color(if *opt_disabled {
                                "text-muted"
                            } else {
                                "text-primary"
                            }))
                            .grow(1.0)
                            .shrink()
                            .truncate()
                            .a11y_hidden(),
                    )
                    .child(
                        el().size(16.0, 16.0).center().a11y_hidden().child(
                            rune::icon(kit.glyph.check_small, 14.0)
                                .color(t.color("text-primary"))
                                .opacity(if selected { 1.0 } else { 0.0 }),
                        ),
                    );
                if *opt_disabled {
                    item = item.opacity(0.5);
                } else {
                    item = item.hover(t.color("menu-item-hover-bg")).focus_ring(
                        1.0,
                        0.0,
                        kit.c.border_focus,
                    );
                    if let Some(choose) = &self.choose {
                        item = choose(i, opt.clone())(item);
                    }
                }
                list = list.child(item);
            }
            let min_menu_w = self.width.max(160.0);
            let mut popover = col()
                .key(content_key)
                .role("listbox")
                .label(name)
                .focus_group()
                .focus_return(trigger_key.clone())
                .min_w(min_menu_w)
                .max_w(min_menu_w.max(384.0))
                .min_h(0.0)
                .shrink()
                .max_h(320.0)
                .fill(t.color("surface-overlay"))
                .border(1.0, t.color("border-base"))
                .child(rune_kit::popover::fit_scroll(list))
                .modal_click_outside(true);
            if let Some(close_modal) = self.close_modal.take() {
                popover = close_modal(popover);
            }
            if let Some(close_esc) = self.close_esc.take() {
                popover = close_esc(popover, trigger_key.clone(), enabled_keys);
            }
            let anchored = rune_kit::popover::anchored(
                &kit,
                popover,
                &trigger_key,
                Placement::BottomStart,
                t.popover_gap(),
            );
            layers.push(match self.anchor_bounds.as_deref() {
                Some(bounds) => anchored.anchored_in(bounds),
                None => anchored,
            });
        }

        root
    }
}
