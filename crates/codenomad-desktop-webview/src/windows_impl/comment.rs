use super::{ICoreWebView2, Rc, RefCell, cdp};
use serde_json::json;

#[derive(Default)]
pub(super) struct World {
    context: Option<i64>,
    generation: u64,
}

type Reply = Rc<RefCell<Option<Box<dyn FnOnce(String)>>>>;

pub(super) fn read(
    world: &Rc<RefCell<World>>,
    view: &ICoreWebView2,
    script: &'static str,
    done: impl FnOnce(String) + 'static,
) -> bool {
    let reply: Reply = Rc::new(RefCell::new(Some(Box::new(done))));
    let (generation, context) = {
        let world = world.borrow();
        (world.generation, world.context)
    };
    if let Some(context) = context {
        evaluate(world, view, context, generation, script, reply);
        return true;
    }

    let target = view.clone();
    let owned = world.clone();
    cdp::send(view, "Page.getFrameTree", json!({}), move |response| {
        let Some(frame) = response
            .as_ref()
            .and_then(|r| r.pointer("/frameTree/frame/id"))
            .and_then(|id| id.as_str())
            .filter(|_| owned.borrow().generation == generation)
        else {
            resolve(&reply, None);
            return;
        };
        let target_copy = target.clone();
        let reply_copy = reply.clone();
        if !cdp::send(
            &target,
            "Page.createIsolatedWorld",
            json!({
                "frameId": frame, "worldName": "codenomad-preview-comment"
            }),
            move |response| {
                let Some(context) = response
                    .and_then(|r| r["executionContextId"].as_i64())
                    .filter(|_| owned.borrow().generation == generation)
                else {
                    resolve(&reply_copy, None);
                    return;
                };
                owned.borrow_mut().context = Some(context);
                evaluate(
                    &owned,
                    &target_copy,
                    context,
                    generation,
                    script,
                    reply_copy,
                );
            },
        ) {
            resolve(&reply, None);
        }
    })
}

pub(super) fn stop(world: &Rc<RefCell<World>>, view: &ICoreWebView2) {
    let context = {
        let mut world = world.borrow_mut();
        world.generation = world.generation.wrapping_add(1);
        world.context
    };
    if let Some(context) = context {
        cdp::send(
            view,
            "Runtime.evaluate",
            json!({
                "contextId": context,
                "expression": super::super::STOP_PREVIEW_COMMENT,
            }),
            |_| {},
        );
    }
}

fn evaluate(
    world: &Rc<RefCell<World>>,
    view: &ICoreWebView2,
    context: i64,
    generation: u64,
    script: &'static str,
    reply: Reply,
) {
    let owned = world.clone();
    let reply_copy = reply.clone();
    if !cdp::send(
        view,
        "Runtime.evaluate",
        json!({
            "contextId": context, "expression": script, "returnByValue": true,
        }),
        move |response| {
            let mut world = owned.borrow_mut();
            if world.generation != generation {
                return;
            }
            let value = response
                .as_ref()
                .and_then(|r| r.pointer("/result/value"))
                .and_then(|v| v.as_str());
            if value.is_none() {
                world.context = None;
            }
            drop(world);
            resolve(&reply_copy, value);
        },
    ) {
        world.borrow_mut().context = None;
        resolve(&reply, None);
    }
}

fn resolve(reply: &Reply, value: Option<&str>) {
    if let Some(done) = reply.borrow_mut().take() {
        done(
            value
                .filter(|v| v.len() <= 8192)
                .unwrap_or_default()
                .to_owned(),
        );
    }
}
