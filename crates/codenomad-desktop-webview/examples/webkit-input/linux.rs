use super::guest::{op, pointer, until};
use codenomad_desktop_webview::{Bounds, EmbeddedWebView, PageOp, ParentWindow};
use gtk::prelude::*;

pub(super) fn pump() {
    let context = gtk::glib::MainContext::default();
    for _ in 0..16 {
        if !context.iteration(false) {
            break;
        }
    }
    std::thread::sleep(std::time::Duration::from_millis(5));
}

pub(super) fn exercise_dialog(view: &EmbeddedWebView, check_focus: impl Fn()) {
    view.set_hidden_rendering(true).unwrap();
    until("confirmation form", || {
        (view.title()? == "Ask").then_some(())
    });
    let page = op(view, PageOp::Tree, None);
    let token = page["document"].as_str();
    assert!(!view.has_script_dialog());
    let point = |kind| pointer(kind, 55., 130.);
    op(view, point("mouseMoved"), token);
    // The press can only finish once someone answers inside the preview.
    let (tx, rx) = std::sync::mpsc::channel();
    view.page_op(point("mousePressed"), token, move |r| tx.send(r).unwrap())
        .unwrap();
    until("question on press", || {
        view.has_script_dialog().then_some(())
    });
    check_focus();
    let pane = |width, height| {
        let area = Bounds::from_logical([27., 33., width, height], 1.).unwrap();
        view.place_script_dialog(Some(area));
        pump();
    };
    pane(400., 240.);
    pane(340., 200.);
    pane(340., 200.);
    pane(400., 240.);
    view.place_script_dialog(None);
    check_focus();
    assert!(view.has_script_dialog());
    view.set_hidden_rendering(true).unwrap();
    pane(400., 240.);
    let ok = until("dialog action", || {
        gtk::Window::list_toplevels()
            .iter()
            .find_map(|w| w.downcast_ref::<gtk::Window>()?.default_widget())
    });
    assert!(ok.activate());
    until("dialog dismissal", || {
        (!view.has_script_dialog()).then_some(())
    });
    until("press reply", || rx.try_recv().ok()).unwrap();
    op(view, point("mouseReleased"), token);
    until("release on original control", || {
        (view.title()? == "answer:true release:login").then_some(())
    });
    check_focus();
}

pub(super) fn run() {
    gtk::gdk::set_allowed_backends("x11");
    gtk::init().unwrap();
    let parent = gtk::Window::new(gtk::WindowType::Toplevel);
    parent.set_default_size(600, 450);
    let entry = gtk::TextView::new();
    let buffer = entry.buffer().unwrap();
    buffer.set_text("Draft");
    entry.set_valign(gtk::Align::End);
    parent.add(&entry);
    parent.show_all();
    entry.grab_focus();
    // Like Rune, keep the edit selection when WebKit claims X11 PRIMARY.
    buffer.remove_selection_clipboard(&gtk::Clipboard::get(&gtk::gdk::SELECTION_PRIMARY));
    buffer.select_range(&buffer.iter_at_offset(1), &buffer.iter_at_offset(4));
    let window = parent.window().unwrap();
    window.focus(0); // X11 CurrentTime; Xvfb runs without a window manager.
    let xid = window.downcast::<gdkx11::X11Window>().unwrap().xid();
    super::guest::exercise(ParentWindow::X11(xid), || {
        assert!(entry.has_focus(), "agent click took the keyboard");
        let (start, end) = buffer.bounds();
        assert_eq!(buffer.text(&start, &end, false).unwrap(), "Draft");
        let (start, end) = buffer.selection_bounds().unwrap();
        assert_eq!((start.offset(), end.offset()), (1, 4));
    });
}
