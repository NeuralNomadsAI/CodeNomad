use super::*;
use std::{cell::RefCell, rc::Rc};
use wasm_bindgen::{JsCast, closure::Closure};
use web_sys::{CloseEvent, Event, MessageEvent, WebSocket};

fn ws_url(base: &str, query: &str) -> Option<String> {
    let http = format!("{base}{LIVE_VOICE_PATH}?{query}");
    if let Some(rest) = http.strip_prefix("https://") {
        Some(format!("wss://{rest}"))
    } else if let Some(rest) = http.strip_prefix("http://") {
        Some(format!("ws://{rest}"))
    } else if let Some(origin) = web_sys::window().and_then(|w| w.location().origin().ok()) {
        let prefix = if let Some(rest) = origin.strip_prefix("https://") {
            format!("wss://{rest}")
        } else if let Some(rest) = origin.strip_prefix("http://") {
            format!("ws://{rest}")
        } else {
            return None;
        };
        let slash = if base.starts_with('/') { "" } else { "/" };
        Some(format!("{prefix}{slash}{base}{LIVE_VOICE_PATH}?{query}"))
    } else {
        None
    }
}

pub(super) fn connect<E: 'static>(
    backend: &Backend,
    wire: Wire<E>,
    wake: Wake,
) -> (Receiver<E>, Sender<OutboundCommand>) {
    let (event_tx, event_rx) = bounded(128);
    let (cmd_tx, cmd_rx) = bounded::<OutboundCommand>(128);
    let Wire {
        query,
        connected,
        parse,
        closed,
        queue_until_open,
    } = wire;

    let Some(url) = ws_url(&backend.base, &query) else {
        let _ = event_tx.try_send(closed(LiveVoiceCloseReason::Connection));
        wake();
        return (event_rx, cmd_tx);
    };
    // A browser WebSocket cannot send the saved server relay's proof header; the relay
    // accepts it in the query, as for EventSource.
    let proof = reqwest::Url::parse(&format!("{}{LIVE_VOICE_PATH}", backend.base))
        .ok()
        .and_then(|http| backend.client.relay_authority(&http).map(str::to_owned));
    let url = match proof {
        Some(proof) => format!("{url}&__codenomad_authority={proof}"),
        None => url,
    };

    let Ok(socket) = WebSocket::new(&url) else {
        let _ = event_tx.try_send(closed(LiveVoiceCloseReason::Connection));
        wake();
        return (event_rx, cmd_tx);
    };

    struct Holders {
        socket: Option<WebSocket>,
        _onopen: Option<Closure<dyn FnMut(Event)>>,
        _onmessage: Option<Closure<dyn FnMut(MessageEvent)>>,
        _onclose: Option<Closure<dyn FnMut(CloseEvent)>>,
        _onerror: Option<Closure<dyn FnMut(Event)>>,
    }

    impl Holders {
        fn cleanup(&mut self) {
            if let Some(ws) = self.socket.take() {
                ws.set_onopen(None);
                ws.set_onmessage(None);
                ws.set_onclose(None);
                ws.set_onerror(None);
                let _ = ws.close();
            }
            self._onopen = None;
            self._onmessage = None;
            self._onclose = None;
            self._onerror = None;
        }
    }

    let holders = Rc::new(RefCell::new(Holders {
        socket: Some(socket.clone()),
        _onopen: None,
        _onmessage: None,
        _onclose: None,
        _onerror: None,
    }));

    let open_tx = event_tx.clone();
    let open_wake = wake.clone();
    // Closed without a value when the socket fails before it opens.
    let (opened_tx, opened_rx) = bounded::<()>(1);
    let mut connected = connected;
    let onopen = Closure::wrap(Box::new(move |_: Event| {
        let _ = opened_tx.try_send(());
        if let Some(connected) = connected.take() {
            let _ = open_tx.try_send(connected);
        }
        open_wake();
    }) as Box<dyn FnMut(Event)>);
    socket.set_onopen(Some(onopen.as_ref().unchecked_ref()));

    let msg_tx = event_tx.clone();
    let msg_wake = wake.clone();
    let onmessage = Closure::wrap(Box::new(move |event: MessageEvent| {
        let Some(text) = event.data().as_string() else {
            let _ = msg_tx.try_send(closed(LiveVoiceCloseReason::InvalidMessage));
            msg_wake();
            return;
        };
        let event = parse(&text).unwrap_or_else(|| closed(LiveVoiceCloseReason::InvalidMessage));
        let _ = msg_tx.try_send(event);
        msg_wake();
    }) as Box<dyn FnMut(MessageEvent)>);
    socket.set_onmessage(Some(onmessage.as_ref().unchecked_ref()));

    let close_tx = event_tx.clone();
    let close_wake = wake.clone();
    let close_holders = holders.clone();
    let onclose = Closure::wrap(Box::new(move |event: CloseEvent| {
        let reason = LiveVoiceCloseReason::from_close_frame(event.code(), &event.reason());
        let _ = close_tx.try_send(closed(reason));
        close_wake();
        close_holders.borrow_mut().cleanup();
    }) as Box<dyn FnMut(CloseEvent)>);
    socket.set_onclose(Some(onclose.as_ref().unchecked_ref()));

    let err_tx = event_tx;
    let err_wake = wake;
    let err_holders = holders.clone();
    let onerror = Closure::wrap(Box::new(move |_: Event| {
        let _ = err_tx.try_send(closed(LiveVoiceCloseReason::Connection));
        err_wake();
        err_holders.borrow_mut().cleanup();
    }) as Box<dyn FnMut(Event)>);
    socket.set_onerror(Some(onerror.as_ref().unchecked_ref()));

    {
        let mut h = holders.borrow_mut();
        h._onopen = Some(onopen);
        h._onmessage = Some(onmessage);
        h._onclose = Some(onclose);
        h._onerror = Some(onerror);
    }

    let send_holders = holders;
    let cancelled = queue_until_open.then(|| cmd_tx.clone());
    wasm_bindgen_futures::spawn_local(async move {
        if let Some(cancelled) = cancelled {
            let opened = async {
                let _ = opened_rx.recv().await;
            };
            futures_lite::future::or(opened, cancelled.closed()).await;
        }
        while let Ok(cmd) = cmd_rx.recv().await {
            // A dictation cancelled before its socket opened sends nothing.
            if queue_until_open && cmd_rx.is_closed() {
                break;
            }
            match cmd {
                OutboundCommand::Text(text) => {
                    if let Some(ws) = send_holders.borrow().socket.as_ref()
                        && ws.ready_state() == WebSocket::OPEN
                    {
                        let _ = ws.send_with_str(&text);
                    }
                }
                OutboundCommand::Close => {
                    send_holders.borrow_mut().cleanup();
                    break;
                }
            }
        }
        send_holders.borrow_mut().cleanup();
    });

    (event_rx, cmd_tx)
}
