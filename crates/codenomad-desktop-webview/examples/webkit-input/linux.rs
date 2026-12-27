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
    gtk::init().unwrap();
    let parent = gtk::Window::new(gtk::WindowType::Toplevel);
    parent.set_default_size(600, 450);
    parent.show_all();
    let xid = parent
        .window()
        .unwrap()
        .downcast::<gdkx11::X11Window>()
        .unwrap()
        .xid();
    super::guest::exercise(ParentWindow::X11(xid), || {});
}
