use super::preferences::{ComposerCaretPins, Preferences, draft_sig, fnv1a_bytes, valid_extent};
use crate::State;
use rune::{El, Tx};
use rune_theme_codenomad::layout;

impl Preferences {
    pub(crate) fn agent_focus_probe(
        s: &State,
        cx: &rune::Cx<State>,
        scroll_stack: bool,
    ) -> Option<El> {
        let p = &s.tool_diff_preferences;
        let Some((field_key, inner_scroll)) = Self::focused_agent_control(s) else {
            p.last_agent_focus.set(None);
            return None;
        };
        let key_hash = fnv1a_bytes(&field_key) ^ (field_key.len() as u64);
        let edit_sig = crate::agent::focused_field_edit(s).map(draft_sig);
        let field_layout = layout::layout_rect(cx, &field_key)
            .filter(|r| valid_extent(r[2], r[3]))
            .map(|r| (r[1].round() as i32, r[3].round() as i32));
        let sig = (key_hash, edit_sig, field_layout);
        if !scroll_stack && inner_scroll.is_none() {
            p.last_agent_focus.set(Some(sig));
            return None;
        }
        if p.last_agent_focus.get() == Some(sig) {
            return None;
        }
        let rect_inside = |child: [f32; 4], parent: [f32; 4]| -> bool {
            valid_extent(child[2], child[3])
                && valid_extent(parent[2], parent[3])
                && child[1] >= parent[1] - 0.5
                && child[1] + child[3] <= parent[1] + parent[3] + 0.5
        };
        let field_win = layout::window_layout(cx, &field_key);
        let scroll_win = inner_scroll
            .as_deref()
            .and_then(|scroll_key| layout::window_layout(cx, scroll_key));
        let stack_win = scroll_stack
            .then(|| layout::window_layout(cx, "session-stack"))
            .flatten();
        let in_inner = field_win.is_some_and(|fw| {
            inner_scroll.is_none() || scroll_win.is_some_and(|sw| rect_inside(fw, sw))
        });
        let in_stack = !scroll_stack
            || field_win.is_some_and(|fw| stack_win.is_some_and(|stw| rect_inside(fw, stw)));
        if in_inner && in_stack {
            p.last_agent_focus.set(Some(sig));
            return None;
        }
        let direct_stack_target = if scroll_stack
            && in_inner
            && !in_stack
            && let (Some(fw), Some(sw), Some(stw)) = (field_win, scroll_win, stack_win)
            && valid_extent(fw[2], fw[3])
            && valid_extent(sw[2], sw[3])
            && valid_extent(stw[2], stw[3])
            && sw[3] > stw[3] + 0.5
        {
            let (cur_y, cur_max) = p.stack_scroll.get();
            let delta = if fw[1] < stw[1] - 0.5 {
                fw[1] - stw[1]
            } else if fw[1] + fw[3] > stw[1] + stw[3] + 0.5 {
                (fw[1] + fw[3]) - (stw[1] + stw[3])
            } else {
                0.0
            };
            (delta.abs() > 0.5).then(|| (cur_y + delta).clamp(0.0, cur_max))
        } else {
            None
        };
        let mut probe_hash = key_hash;
        if let Some(((a, f), (th, tl), pre)) = edit_sig {
            probe_hash = probe_hash.rotate_left(7) ^ (a as u64);
            probe_hash = probe_hash.rotate_left(7) ^ (f as u64);
            probe_hash = probe_hash.rotate_left(7) ^ th ^ (tl as u64);
            if let Some((ph, pc)) = pre {
                probe_hash = probe_hash.rotate_left(7) ^ ph;
                if let Some((pa, pb)) = pc {
                    probe_hash = probe_hash.rotate_left(7) ^ (pa as u64) ^ ((pb as u64) << 16);
                }
            }
        }
        if let Some((ly, lh)) = field_layout {
            probe_hash =
                probe_hash.rotate_left(7) ^ (ly as u32 as u64) ^ ((lh as u32 as u64) << 32);
        }
        let probe_key = format!("agent-focus-{field_key}-{probe_hash:x}");
        Some(
            layout::layout_probe(probe_key).on_layout_tx(move |s: &mut State, _, tx| {
                if s.screen.is_launcher()
                    || Self::focused_agent_control(s).is_none_or(|(key, _)| key != field_key)
                {
                    tx.live_only();
                    return;
                }
                s.tool_diff_preferences.last_agent_focus.set(Some(sig));
                tx.instant();
                tx.scroll_into_view(field_key.clone());
                if let Some(target_y) = direct_stack_target {
                    tx.scroll_to_y("session-stack", target_y);
                } else if scroll_stack && let Some(scroll_key) = inner_scroll.clone() {
                    tx.scroll_into_view(scroll_key);
                }
            }),
        )
    }

    pub(crate) fn watch_stack_wheel(&self, scroll_stack: bool, revision: u64) -> bool {
        scroll_stack
            && (self.follow_stack_caret.get().is_some()
                || self.stack_caret_fired_rev == Some(revision))
    }

    pub(crate) fn stack_wheel(s: &mut State, dy: f32, tx: &mut Tx) -> bool {
        if s.screen.is_launcher() || !dy.is_finite() || dy.abs() <= 0.001 {
            return false;
        }
        let p = &mut s.tool_diff_preferences;
        p.follow_stack_caret.set(None);
        if p.stack_caret_fired_rev == Some(s.revision) {
            let (cur_y, cur_max) = p.stack_scroll.get();
            let target = (cur_y - dy).clamp(0.0, cur_max);
            let moved = (target - cur_y).abs() > 0.5;
            p.stack_scroll.set((target, cur_max));
            p.pinned_caret = None;
            tx.instant();
            tx.scroll_to_y("session-stack", target);
            return moved;
        }
        false
    }

    pub(crate) fn composer_caret_plan(
        s: &State,
        cx: &rune::Cx<State>,
        scroll_stack: bool,
    ) -> (ComposerCaretPins, Option<El>) {
        let p = &s.tool_diff_preferences;
        let held_pins = p
            .pinned_caret
            .and_then(|(pins, rev)| (rev == s.revision).then_some(pins))
            .unwrap_or_default();
        if !s.draft.focused {
            p.last_draft_sig.set(None);
            p.follow_stack_caret.set(None);
            return (held_pins, None);
        }
        let sig = draft_sig(&s.draft);
        let armed = p.reveal_composer_caret;
        if !scroll_stack {
            p.last_draft_sig.set(Some(sig));
            p.follow_stack_caret.set(None);
            if !armed {
                return (held_pins, None);
            }
        }
        let prev_sig = p.last_draft_sig.get();
        let sig_changed = prev_sig != Some(sig);
        // Keep Rune's caret_watch active only while armed or scrolling the stack so normal
        // desktop typing does not force a second commit on every horizontal caret advance.
        let caret = layout::caret_rect(cx, "composer");
        let Some(caret) = caret else {
            let needs_reveal = match (
                layout::window_layout(cx, "composer"),
                layout::window_layout(cx, "session-stack"),
            ) {
                (Some(c), Some(s_rect))
                    if valid_extent(c[2], c[3]) && valid_extent(s_rect[2], s_rect[3]) =>
                {
                    c[1] >= s_rect[1] + s_rect[3] - 0.5 || c[1] + c[3] <= s_rect[1] + 0.5
                }
                _ => true,
            };
            if scroll_stack
                && needs_reveal
                && (armed || sig_changed || p.follow_stack_caret.get().is_some())
            {
                let probe = layout::layout_probe("composer-focus-reveal").on_layout_tx(
                    move |s: &mut State, _, tx| {
                        if s.screen.is_launcher() || !s.draft.focused {
                            tx.live_only();
                            return;
                        }
                        let p = &mut s.tool_diff_preferences;
                        p.arm_composer_caret_reveal();
                        s.revision += 1;
                        tx.instant();
                        tx.scroll_into_view("composer");
                    },
                );
                return (held_pins, Some(probe));
            }
            return (held_pins, None);
        };
        if scroll_stack && !armed && !sig_changed && p.follow_stack_caret.get().is_none() {
            return (held_pins, None);
        }
        let Some(bounds) = layout::window_layout(cx, "composer") else {
            return (held_pins, None);
        };
        if !valid_extent(bounds[2], bounds[3]) {
            return (held_pins, None);
        }
        if sig_changed {
            p.last_draft_sig.set(Some(sig));
            if scroll_stack {
                p.follow_stack_caret.set(Some((sig, bounds[1])));
            } else {
                p.follow_stack_caret.set(None);
            }
        } else if let Some((_, armed_comp_y)) = p.follow_stack_caret.get()
            && (bounds[1] - armed_comp_y).abs() > 0.5
        {
            p.follow_stack_caret.set(None);
        }
        let following_stack = scroll_stack && p.follow_stack_caret.get().is_some();
        if !armed && !following_stack {
            return (held_pins, None);
        }
        let caret_h = caret[3].max(1.0);
        let rel_top = caret[1] - bounds[1];
        let view_h = bounds[3];
        let (scroll_y, scroll_max) = p.composer_scroll.get();
        let raw_inner = if armed {
            if rel_top + caret_h > view_h {
                rel_top + caret_h - view_h
            } else if rel_top < 0.0 {
                rel_top
            } else {
                0.0
            }
        } else {
            0.0
        };
        let need_inner = armed && scroll_max > 0.5 && raw_inner.abs() > 0.5;
        let actual_inner = if need_inner {
            (scroll_y + raw_inner).clamp(0.0, scroll_max) - scroll_y
        } else {
            0.0
        };
        let inner_pin = need_inner.then_some((
            (scroll_y + rel_top).clamp(0.0, (scroll_max + view_h - caret_h).max(0.0)),
            caret_h,
        ));
        let stack_win = scroll_stack
            .then(|| layout::window_layout(cx, "session-stack"))
            .flatten()
            .filter(|r| valid_extent(r[2], r[3]));
        let need_stack = stack_win.is_some_and(|s_rect| {
            let s_top = (caret[1] - actual_inner) - s_rect[1];
            let s_bottom = s_top + caret_h;
            s_top < -0.5 || s_bottom > s_rect[3] + 0.5
        });
        let stack_pin_y = (rel_top - actual_inner).clamp(0.0, (view_h - caret_h).max(0.0));
        let stack_pin = need_stack.then_some((stack_pin_y, caret_h));
        if !need_inner && !need_stack && !armed {
            return (held_pins, None);
        }
        let pins = ComposerCaretPins {
            inner: inner_pin.or(held_pins.inner),
            stack: stack_pin.or(held_pins.stack),
        };
        let epoch = p.composer_caret_epoch;
        let key = if armed {
            format!("composer-caret-{epoch}")
        } else {
            format!(
                "stack-caret-{}-{}-{}-{}-{}-{}",
                sig.0.0,
                sig.0.1,
                sig.1.0,
                sig.1.1,
                sig.2.map_or(0, |(h, _)| h),
                stack_pin_y.round() as i32
            )
        };
        let reveal_pins = ComposerCaretPins {
            inner: inner_pin,
            stack: stack_pin,
        };
        let mounted_comp_y = bounds[1];
        let mounted_stack_y = p.stack_scroll.get().0;
        let probe = layout::layout_probe(key).on_layout_tx(move |s: &mut State, _, tx| {
            let p = &mut s.tool_diff_preferences;
            if s.screen.is_launcher()
                || !s.draft.focused
                || (armed && (p.composer_caret_epoch != epoch || !p.reveal_composer_caret))
                || (!armed && p.follow_stack_caret.get().is_none())
            {
                tx.live_only();
                return;
            }
            if !armed {
                let comp_drawn = p.composer_bounds.get();
                let moved_comp =
                    comp_drawn[3] > 0.0 && (comp_drawn[1] - mounted_comp_y).abs() > 0.5;
                let moved_stack = (p.stack_scroll.get().0 - mounted_stack_y).abs() > 0.5;
                if moved_comp || moved_stack {
                    p.follow_stack_caret.set(None);
                    tx.live_only();
                    return;
                }
            }
            if draft_sig(&s.draft) != sig {
                p.reveal_composer_caret = false;
                tx.live_only();
                return;
            }
            p.reveal_composer_caret = false;
            if need_stack {
                p.follow_stack_caret.set(None);
            }
            if need_inner || need_stack {
                s.revision += 1;
                s.tool_diff_preferences.pinned_caret = Some((reveal_pins, s.revision));
                if need_stack {
                    s.tool_diff_preferences.stack_caret_fired_rev = Some(s.revision);
                }
                tx.instant();
                if need_inner {
                    tx.scroll_into_view("composer-caret-pin");
                }
                if need_stack {
                    tx.scroll_into_view("stack-caret-pin");
                }
            } else {
                tx.live_only();
            }
        });
        (pins, Some(probe))
    }
}
