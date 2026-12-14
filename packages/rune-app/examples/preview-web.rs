//! Chromium fixture for the Web preview host. No application or backend startup.
fn main() {}

#[cfg(all(target_arch = "wasm32", feature = "test-support", not(test)))]
use codenomad_client::backend;

#[cfg(all(target_arch = "wasm32", feature = "test-support", not(test)))]
mod strings {
    pub fn t(key: &str) -> &str {
        key
    }
}

#[cfg(all(target_arch = "wasm32", feature = "test-support", not(test)))]
#[path = "../src/preview"]
#[allow(dead_code)]
mod preview {
    mod bridge;
    mod web;

    // The fixture only exercises framing, without a Rune layout or window.
    mod viewport_picker {
        #[derive(Clone, Copy, Debug, PartialEq)]
        pub struct Frame {
            pub rect: [f64; 4],
            pub scale: f64,
            pub insets: [f64; 4],
        }
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub struct Preset;
        impl Preset {
            pub fn fit(self, _: [f32; 4], _: Option<[f32; 4]>) -> Option<Frame> {
                unreachable!()
            }
        }
    }

    use std::{cell::RefCell, sync::Arc};
    use wasm_bindgen::prelude::*;

    thread_local! {
        static HOST: RefCell<web::PlatformHost> = RefCell::default();
    }

    #[wasm_bindgen]
    pub fn ensure(url: &str, sidecar: bool, restricted: bool) {
        let kind = if sidecar {
            web::ViewKind::SideCar
        } else {
            web::ViewKind::WebPreview
        };
        HOST.with_borrow_mut(|host| {
            host.ensure(
                None,
                (kind, "session".into()),
                url,
                restricted,
                None,
                Arc::new(|| {}),
            );
            host.set_comment_mode(true);
        });
    }

    #[wasm_bindgen]
    pub fn document_id() -> Option<String> {
        HOST.with_borrow(web::PlatformHost::document)
    }

    #[wasm_bindgen]
    pub fn events() -> Vec<String> {
        HOST.with_borrow_mut(|host| {
            host.poll_bridge()
                .into_iter()
                .map(|message| match message {
                    bridge::Message::Location(path, ..) => path,
                    bridge::Message::Select(target) => target.tag,
                })
                .collect()
        })
    }
}
