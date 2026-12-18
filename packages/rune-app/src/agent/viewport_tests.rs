use super::{Handle, Ui, bounded};
use crate::{Phase, State, init, view};
use rune::{Env, Runtime};

mod controls_and_settlement;
mod focused_caret;
mod keyboard_and_resize;
mod timeline_banner_dock;
mod touch_drag;
mod touch_drag_followups;
mod wheel_and_dock;
mod wheel_and_dock_reveals;

fn state() -> State {
    let (jobs, _) = bounded(1);
    let (stop, _) = bounded(1);
    let (_, results) = bounded(1);
    let mut ui = Ui::new(Handle::test(jobs, stop, results));
    ui.reading = false;
    ui.known = true;
    ui.mark_pending_known();
    ui.online = true;
    let mut state = init();
    state.phase = Phase::Ready;
    state.agent = Some(ui);
    state
}
fn runtime(state: State, size: (f32, f32)) -> Runtime<State> {
    let mut rt = Runtime::new(state, view, size, Env::new(false, 1.0));
    settle(&mut rt);
    rt
}
fn settle(rt: &mut Runtime<State>) {
    for _ in 0..30 {
        rt.frame(0.02);
    }
}

struct ComposerProbe {
    path: String,
    rect: [f32; 4],
    caret: Option<[f32; 4]>,
}

fn composer_element(rt: &Runtime<State>, key: &str) -> ComposerProbe {
    let node = rt
        .elements()
        .into_iter()
        .find(|e| e.path.contains("/composer/") && e.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("missing composer {key}"));
    ComposerProbe {
        path: node.path,
        rect: node.rect,
        caret: node.caret,
    }
}

fn visible(rt: &Runtime<State>, key: &str) {
    let node = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("missing {key}"));
    let (stack_w, stack_h) = rt
        .elements()
        .iter()
        .find(|e| e.key.as_deref() == Some("session-stack"))
        .map_or((f32::INFINITY, f32::INFINITY), |e| {
            (e.visible[2], e.visible[3])
        });
    assert!(
        node.rect[2] > 0.0
            && node.rect[3] > 0.0
            && node.visible[2] >= node.rect[2].min(stack_w) - 1.0
            && node.visible[3] >= node.rect[3].min(stack_h) - 1.0,
        "{key} must be a usable visible control: rect={:?} visible={:?}, layout={:?}",
        node.rect,
        node.visible,
        rt.elements()
            .iter()
            .filter_map(|e| {
                let key = e.key.as_deref()?;
                matches!(
                    key,
                    "application-shell" | "session-shell" | "session-stack" | "session-composer"
                )
                .then_some((key, e.rect, e.visible))
            })
            .collect::<Vec<_>>()
    );
}
fn reveal_element(rt: &mut Runtime<State>, key: &str) {
    rt.update(|_, tx| {
        tx.scroll_into_view(key.to_owned());
        tx.instant();
    });
    settle(rt);
    visible(rt, key);
}

fn seed_passages(state: &mut State, count: usize) {
    state
        .workspace
        .get_or_insert_with(crate::workspace::Ui::new);
    state.chat_title = "Keyboard viewport".into();
    for i in 0..count {
        state.messages.push(
            crate::Message {
                usage: None,
                id: format!("passage-{i:02}"),
                role: if i % 2 == 0 { "user" } else { "assistant" }.into(),
                completed: true,
                body: format!(
                    "Keyboard passage {i} with enough prose to wrap differently between narrow portrait and wider landscape viewports."
                ),
                parts: vec![],
            }
            .into(),
        );
    }
}

fn element_rect(rt: &Runtime<State>, key: &str) -> [f32; 4] {
    rt.elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("missing {key}"))
        .rect
}

fn resize(rt: &mut Runtime<State>, size: (f32, f32)) {
    rt.set_viewport(size, 1.0);
    settle(rt);
}
