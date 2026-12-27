use codenomad_desktop_webview::ParentWindow;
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

pub(super) fn run() {
    gtk::gdk::set_allowed_backends("x11");
    gtk::init().unwrap();
    let parent = gtk::Window::new(gtk::WindowType::Toplevel);
    parent.set_default_size(600, 450);
    let entry = gtk::Entry::new();
    entry.set_text("Draft");
    entry.set_valign(gtk::Align::End);
    parent.add(&entry);
    parent.show_all();
    entry.grab_focus();
    entry.select_region(1, 4);
    let window = parent.window().unwrap();
    window.focus(0); // X11 CurrentTime; Xvfb runs without a window manager.
    let xid = window.downcast::<gdkx11::X11Window>().unwrap().xid();
    super::guest::exercise(ParentWindow::X11(xid), || {
        assert!(entry.has_focus(), "agent click took the keyboard");
        assert_eq!(entry.text(), "Draft");
        assert_eq!(entry.selection_bounds(), Some((1, 4)));
    });
}
