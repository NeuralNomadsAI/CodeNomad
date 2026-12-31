// WebKitGTK in a GTK window that becomes a child of the `ui` window. Both must be on X11.
//
// GTK runs on the window's own thread, but `ui` has its own loop: a small thread sleeps on GLib's
// descriptors and wakes that loop, and the application's next poll runs GLib.
#include <X11/Xatom.h>
#include <gdk/gdkx.h>
#include <gtk/gtk.h>
#include <locale.h>
#include <poll.h>
#include <pthread.h>
#include <sys/eventfd.h>
#include <unistd.h>
#include <webkit2/webkit2.h>
#include "host.h"

uint64_t blood_ui_set_title(uint64_t host, const uint8_t *title, uint64_t n);
void cw_close(uint64_t view);
void cw_wake(uint64_t view);

#define WORLD "codenomad-browser"
#define COMMENT_WORLD "codenomad-preview-comment"

typedef struct View {
    Queue q;
    int refs, kind;
    bool restricted, popup, popups, visible, on_screen, offline_load, failed;
    bool agent;  // The agent touched the page last: its file chooser stays shut.
    bool parked; // Mapped out of sight, only so that the page draws.
    char *origin, *scope_origin, *prefix, *relay, *logical, *folder;
    WebKitWebView *web;
    GtkWidget *window;  // The child of the `ui` window, or the popup itself.
    GtkWidget *drawing; // Holds a hidden popup's page while it draws.
    struct View *opener; // Until the popup is announced.
    gulong downloads;
    int cookies; // Still being stored: the first page waits for them.
    char *waiting;
    WebKitBackForwardListItem *kept[3];
    uint32_t seen;
    int x, y;
    double zoom, fit; // `fit` is what GTK's whole-number scale leaves of the window's.
    struct View *next;
} View;

#define VIEW(view) ((View *)(uintptr_t)(view))
#define ID(view) ((uint64_t)(uintptr_t)(view))

static View *views;

static void unref(View *v) {
    if (--v->refs) return;
    free(v->origin); free(v->scope_origin); free(v->prefix); free(v->relay); free(v->logical); free(v->folder); free(v->waiting);
    free(v);
}

// ---- GLib inside `ui`'s loop ----

static struct {
    pthread_mutex_t lock;
    pthread_cond_t armed;
    struct pollfd fds[64];
    int count, timeout, wake;
    uint64_t host;
    bool ready;
} pump = { .lock = PTHREAD_MUTEX_INITIALIZER, .armed = PTHREAD_COND_INITIALIZER };

static void *watch(void *unused) {
    (void)unused;
    struct pollfd fds[65];
    for (;;) {
        pthread_mutex_lock(&pump.lock);
        while (!pump.ready) pthread_cond_wait(&pump.armed, &pump.lock);
        pump.ready = false;
        int count = pump.count, timeout = pump.timeout;
        uint64_t host = pump.host;
        memcpy(fds, pump.fds, (size_t)count * sizeof *fds);
        uint64_t told;
        if (read(pump.wake, &told, sizeof told) < 0) {} // From here on, it means a newer list.
        pthread_mutex_unlock(&pump.lock);
        fds[count] = (struct pollfd){ .fd = pump.wake, .events = POLLIN };
        while (poll(fds, (nfds_t)count + 1, timeout) < 0 && errno == EINTR) {}
        if (!fds[count].revents) blood_ui_post_event(host, 1, 0, 0, 0);
    }
    return NULL;
}

// Tells the thread what GLib waits for now. Everything that can give GLib work ends with this.
static void arm(void) {
    GMainContext *context = g_main_context_default();
    if (!views || !g_main_context_acquire(context)) return;
    GPollFD fds[64];
    int priority, timeout = -1;
    g_main_context_prepare(context, &priority);
    int count = g_main_context_query(context, priority, &timeout, fds, 64);
    g_main_context_release(context);
    if (count > 64) { count = 64; timeout = 10; }
    pthread_mutex_lock(&pump.lock);
    for (int i = 0; i < count; i++) pump.fds[i] = (struct pollfd){ .fd = fds[i].fd, .events = (short)fds[i].events };
    pump.count = count;
    pump.timeout = timeout;
    pump.host = views->q.host;
    pump.ready = true;
    uint64_t one = 1;
    if (write(pump.wake, &one, sizeof one) < 0) {} // Full means it is told already.
    pthread_cond_signal(&pump.armed);
    pthread_mutex_unlock(&pump.lock);
}

static void turn(void) {
    for (int i = 0; i < 64 && g_main_context_iteration(NULL, FALSE); i++) {}
}

static bool start_gtk(void) {
    static int state;
    if (state) return state > 0;
    state = -1;
    gdk_set_allowed_backends("x11");
    // Not the numbers: the rest of the program formats them with a point.
    gtk_disable_setlocale();
    setlocale(LC_CTYPE, "");
    setlocale(LC_MESSAGES, "");
    if (!gtk_init_check(NULL, NULL)) return false;
    pthread_t thread;
    if ((pump.wake = eventfd(0, EFD_NONBLOCK | EFD_CLOEXEC)) < 0 || pthread_create(&thread, NULL, watch, NULL)) return false;
    pthread_detach(thread);
    state = 1;
    return true;
}

// ---- The `ui` window ----

typedef struct { Window window; char *title; } Found;

static char *property(Display *display, Window window, const char *name, Atom type, unsigned long *value) {
    Atom actual;
    int format;
    unsigned long count, rest;
    unsigned char *data = NULL;
    if (XGetWindowProperty(display, window, XInternAtom(display, name, False), 0, 1024, False, type, &actual, &format, &count, &rest, &data) != Success || !data)
        return NULL;
    char *text = NULL;
    if (actual == type && count) {
        if (value) *value = *(unsigned long *)(void *)data;
        text = copy_of(value ? "" : (char *)data);
    }
    XFree(data);
    return text;
}

static void look(Display *display, Window from, int depth, GArray *found) {
    Window root, parent, *children = NULL;
    unsigned int count = 0;
    if (!XQueryTree(display, from, &root, &parent, &children, &count)) return;
    for (unsigned int i = 0; i < count; i++) {
        unsigned long pid = 0;
        free(property(display, children[i], "_NET_WM_PID", XA_CARDINAL, &pid));
        if (pid == (unsigned long)getpid()) {
            if (!gdk_x11_window_lookup_for_display(gdk_display_get_default(), children[i])) {
                Found f = { children[i], property(display, children[i], "_NET_WM_NAME", XInternAtom(display, "UTF8_STRING", False), NULL) };
                g_array_append_val(found, f);
            }
        } else if (depth) look(display, children[i], depth - 1, found);
    }
    if (children) XFree(children);
}

// `ui` does not give its X11 window. This process's windows carry its number; among several, a title
// set for a moment names the right one.
static Window window_of(uint64_t host) {
    Display *display = gdk_x11_get_default_xdisplay();
    GArray *found = g_array_new(FALSE, FALSE, sizeof(Found));
    gdk_x11_display_error_trap_push(gdk_display_get_default());
    look(display, DefaultRootWindow(display), 2, found);
    Window window = found->len == 1 ? g_array_index(found, Found, 0).window : None;
    char mark[64];
    int n = snprintf(mark, sizeof mark, "codenomad-%llx", (unsigned long long)host);
    if (found->len > 1 && blood_ui_set_title(host, (uint8_t *)mark, (uint64_t)n)) {
        const char *title = "";
        // `ui` talks to the server on its own connection.
        for (int tries = 0; !window && tries < 100; tries++, g_usleep(2000)) {
            for (guint i = 0; i < found->len && !window; i++) {
                Found *f = &g_array_index(found, Found, i);
                char *now = property(display, f->window, "_NET_WM_NAME", XInternAtom(display, "UTF8_STRING", False), NULL);
                if (now && !strcmp(now, mark)) { window = f->window; title = f->title ? f->title : ""; }
                free(now);
            }
        }
        blood_ui_set_title(host, (const uint8_t *)title, strlen(title));
    }
    gdk_x11_display_error_trap_pop_ignored(gdk_display_get_default());
    for (guint i = 0; i < found->len; i++) free(g_array_index(found, Found, i).title);
    g_array_free(found, TRUE);
    return window;
}

static bool attach(View *v, Window parent) {
    GdkDisplay *display = gdk_display_get_default();
    gdk_x11_display_error_trap_push(display);
    XReparentWindow(gdk_x11_get_default_xdisplay(), GDK_WINDOW_XID(gtk_widget_get_window(v->window)), parent, 0, 0);
    return gdk_x11_display_error_trap_pop(display) == 0;
}

static void move(View *v, int x, int y) {
    XMoveWindow(gdk_x11_get_default_xdisplay(), GDK_WINDOW_XID(gtk_widget_get_window(v->window)), x, y);
}

// ---- What the engine reports ----

static uint32_t flags_of(View *v) {
    return (webkit_web_view_can_go_back(v->web) ? FLAG_BACK : 0) | (webkit_web_view_can_go_forward(v->web) ? FLAG_FORWARD : 0);
}

static void report(View *v, uint32_t kind, uint32_t flags, const char *text) {
    v->seen = flags_of(v);
    push(&v->q, kind, v->seen | flags, 0, text ? copy_of(text) : NULL, NULL);
}

static const char *url_of(View *v) {
    const char *url = webkit_web_view_get_uri(v->web);
    return url ? url : "";
}

static bool allowed(View *v, const char *url) {
    return *v->prefix ? allows(false, url, v->scope_origin, v->prefix) : allows(false, url, v->origin, "");
}

// A popup is named by its page, or by its site until the page has a title.
static void retitle(View *v) {
    if (!v->popup || !v->web) return;
    const char *title = webkit_web_view_get_title(v->web), *url = url_of(v);
    char *own = NULL;
    if (!title || !*title) {
        uint8_t out[4200];
        title = own = text_of(out, (size_t)cn_webview_title((const uint8_t *)url, strlen(url), (const uint8_t *)v->relay, strlen(v->relay),
                                                           (const uint8_t *)v->logical, strlen(v->logical), out, sizeof out));
    }
    gtk_window_set_title(GTK_WINDOW(v->window), title);
    free(own);
}

static void on_load(WebKitWebView *web, WebKitLoadEvent event, View *v) {
    (void)web;
    if (v->q.closed) return;
    if (event == WEBKIT_LOAD_STARTED) {
        v->failed = false;
        report(v, EV_STARTING, 0, url_of(v));
    } else if (event == WEBKIT_LOAD_COMMITTED || event == WEBKIT_LOAD_FINISHED) {
        retitle(v);
        if (*url_of(v)) report(v, EV_SOURCE, 0, url_of(v));
        if (event == WEBKIT_LOAD_FINISHED) report(v, EV_COMPLETED, v->failed ? 0 : FLAG_OK, NULL);
    }
}

static gboolean on_failed(WebKitWebView *web, WebKitLoadEvent event, char *url, GError *error, View *v) {
    (void)web; (void)event; (void)url; (void)error;
    v->failed = true; // The end of the load follows.
    return FALSE;
}

// A page can change its address without a navigation.
static void on_url(WebKitWebView *web, GParamSpec *spec, View *v) {
    (void)spec;
    if (!v->q.closed && !webkit_web_view_is_loading(web) && *url_of(v)) report(v, EV_SOURCE, 0, url_of(v));
}

// The title can come after the end of the load.
static void on_title(WebKitWebView *web, GParamSpec *spec, View *v) {
    (void)web; (void)spec;
    retitle(v);
    cw_wake(ID(v));
}

static const char *target_of(WebKitNavigationAction *action) {
    const char *url = webkit_uri_request_get_uri(webkit_navigation_action_get_request(action));
    return url ? url : "";
}

static gboolean on_policy(WebKitWebView *web, WebKitPolicyDecision *decision, WebKitPolicyDecisionType type, View *v) {
    bool offline = v->kind == KIND_OFFLINE, ok = false;
    if (type == WEBKIT_POLICY_DECISION_TYPE_RESPONSE) {
        WebKitResponsePolicyDecision *response = WEBKIT_RESPONSE_POLICY_DECISION(decision);
        if (webkit_response_policy_decision_is_mime_type_supported(response)) return FALSE;
        const char *url = webkit_uri_response_get_uri(webkit_response_policy_decision_get_response(response));
        if (!v->q.closed && !offline && allows(true, url ? url : "", v->origin, "")) return FALSE;
        webkit_policy_decision_ignore(decision);
        return TRUE;
    }
    const char *url = target_of(webkit_navigation_policy_decision_get_navigation_action(WEBKIT_NAVIGATION_POLICY_DECISION(decision)));
    if (v->q.closed) {
    } else if (type == WEBKIT_POLICY_DECISION_TYPE_NEW_WINDOW_ACTION) {
        ok = !offline && (!*url || allowed(v, url));
        if (ok && !v->popups) {
            ok = false;
            if (*url) webkit_web_view_load_uri(web, url);
        }
    } else if (offline) {
        ok = !g_ascii_strcasecmp(url, "about:srcdoc") || (v->offline_load && !g_ascii_strcasecmp(url, "about:blank"));
        if (!ok) push(&v->q, EV_BLOCKED, 0, 0, NULL, NULL);
        else if (g_ascii_strcasecmp(url, "about:srcdoc")) v->offline_load = false;
    } else if ((ok = allowed(v, url))) {
        char *next = origin_of(url);
        if (*next) set_text(&v->origin, next); else free(next);
    }
    if (ok) webkit_policy_decision_use(decision); else webkit_policy_decision_ignore(decision);
    return TRUE;
}

static gboolean on_permission(WebKitWebView *web, WebKitPermissionRequest *request, View *v) {
    (void)web; (void)v;
    webkit_permission_request_deny(request);
    return TRUE;
}

static gboolean on_menu(WebKitWebView *web, WebKitContextMenu *menu, GdkEvent *event, WebKitHitTestResult *hit, View *v) {
    (void)web; (void)menu; (void)event; (void)hit;
    return v->restricted;
}

static gboolean on_dialog(WebKitWebView *web, WebKitScriptDialog *dialog, View *v) {
    (void)web;
    if (!v->restricted) return FALSE;
    WebKitScriptDialogType type = webkit_script_dialog_get_dialog_type(dialog);
    if (type == WEBKIT_SCRIPT_DIALOG_CONFIRM || type == WEBKIT_SCRIPT_DIALOG_BEFORE_UNLOAD_CONFIRM)
        webkit_script_dialog_confirm_set_confirmed(dialog, FALSE);
    webkit_script_dialog_close(dialog);
    return TRUE;
}

static gboolean on_destination(WebKitDownload *download, char *suggested, void *unused) {
    (void)unused;
    const char *downloads = g_get_user_special_dir(G_USER_DIRECTORY_DOWNLOAD);
    char *folder = downloads ? g_strdup(downloads) : g_build_filename(g_get_home_dir(), "Downloads", NULL);
    char *path = g_mkdir_with_parents(folder, 0700) ? NULL : download_path(folder, suggested);
    char *url = path ? g_filename_to_uri(path, NULL, NULL) : NULL;
    if (url) webkit_download_set_destination(download, url); else webkit_download_cancel(download);
    g_free(url); free(path); g_free(folder);
    return TRUE;
}

// The signal is the context's, which several views share.
static void on_download(WebKitWebContext *context, WebKitDownload *download, View *v) {
    (void)context;
    if (webkit_download_get_web_view(download) != v->web) return;
    const char *url = webkit_uri_request_get_uri(webkit_download_get_request(download));
    webkit_download_set_allow_overwrite(download, FALSE);
    if (v->q.closed || v->kind == KIND_OFFLINE || !allows(true, url ? url : "", v->origin, "")) webkit_download_cancel(download);
    else g_signal_connect(download, "decide-destination", G_CALLBACK(on_destination), NULL);
}

// A site can ask for a file well after its click handler returned: the agent's click counts until the
// person's next one. The agent's steps go straight to the view's own signals, never through this one.
static gboolean on_event(GtkWidget *widget, GdkEvent *event, View *v) {
    (void)widget;
    GdkEventType type = gdk_event_get_event_type(event);
    if (type == GDK_BUTTON_PRESS || type == GDK_TOUCH_BEGIN || type == GDK_KEY_PRESS) v->agent = false;
    return FALSE;
}

static gboolean on_chooser(WebKitWebView *web, WebKitFileChooserRequest *request, View *v) {
    (void)web;
    if (!v->agent) return FALSE;
    webkit_file_chooser_request_cancel(request);
    return TRUE;
}

static GtkWidget *on_create(WebKitWebView *web, WebKitNavigationAction *action, View *v);

static View *view_new(uint64_t host, int kind) {
    View *v = calloc(1, sizeof *v);
    if (!v) abort();
    *v = (View){ .q.host = host, .kind = kind, .refs = 1, .zoom = 1, .fit = 1, .next = views };
    v->origin = copy_of(""); v->scope_origin = copy_of(""); v->prefix = copy_of("");
    v->relay = copy_of(""); v->logical = copy_of(""); v->folder = copy_of("");
    views = v;
    return v;
}

static void connect(View *v, WebKitWebView *web) {
    v->web = web;
    static const struct { const char *name; void (*handler)(void); } signals[] = {
        { "load-changed", G_CALLBACK(on_load) }, { "load-failed", G_CALLBACK(on_failed) }, { "notify::uri", G_CALLBACK(on_url) },
        { "notify::title", G_CALLBACK(on_title) }, { "decide-policy", G_CALLBACK(on_policy) }, { "create", G_CALLBACK(on_create) },
        { "permission-request", G_CALLBACK(on_permission) }, { "context-menu", G_CALLBACK(on_menu) }, { "script-dialog", G_CALLBACK(on_dialog) },
        { "event", G_CALLBACK(on_event) }, { "run-file-chooser", G_CALLBACK(on_chooser) },
    };
    for (size_t i = 0; i < G_N_ELEMENTS(signals); i++) g_signal_connect(web, signals[i].name, signals[i].handler, v);
    v->downloads = g_signal_connect(webkit_web_view_get_context(web), "download-started", G_CALLBACK(on_download), v);
}

// ---- Popups ----

static gboolean on_popup_delete(GtkWidget *window, GdkEvent *event, View *v) {
    (void)event;
    gtk_widget_hide(window);
    push(&v->q, EV_CLOSED, 0, 0, NULL, NULL);
    return TRUE; // The application closes the view, and with it the page.
}

static void on_popup_close(WebKitWebView *web, View *v) { (void)web; on_popup_delete(v->window, NULL, v); }

static View *popup_new(View *opener, WebKitWebView *web, int w, int h) {
    View *v = view_new(opener->q.host, KIND_PREVIEW);
    v->popup = v->popups = true;
    set_text(&v->relay, copy_of(opener->relay));
    set_text(&v->logical, copy_of(opener->logical));
    set_text(&v->folder, copy_of(opener->folder));
    v->window = gtk_window_new(GTK_WINDOW_TOPLEVEL);
    gtk_window_set_default_size(GTK_WINDOW(v->window), w, h);
    gtk_container_add(GTK_CONTAINER(v->window), GTK_WIDGET(web));
    connect(v, web);
    g_signal_connect(v->window, "delete-event", G_CALLBACK(on_popup_delete), v);
    g_signal_connect(web, "close", G_CALLBACK(on_popup_close), v);
    return v;
}

// WebKitGTK gives the window's size only once `create` has returned.
static void on_ready(WebKitWebView *web, View *v) {
    View *opener = v->opener;
    v->opener = NULL;
    if (!opener) return;
    if (opener->q.popups >= MAX_POPUPS) { cw_close(ID(v)); return; }
    GdkRectangle size;
    webkit_window_properties_get_geometry(webkit_web_view_get_window_properties(web), &size);
    gtk_window_set_default_size(GTK_WINDOW(v->window), size.width > 0 ? CLAMP(size.width, 240, 1600) : 600,
                                size.height > 0 ? CLAMP(size.height, 160, 1200) : 800);
    push(&v->q, EV_CREATED, FLAG_OK, 0, NULL, NULL);
    push(&opener->q, EV_POPUP, opener->on_screen ? FLAG_OK : 0, ID(v), NULL, NULL);
}

static GtkWidget *on_create(WebKitWebView *web, WebKitNavigationAction *action, View *v) {
    const char *url = target_of(action); // Empty for `window.open("")`.
    if (v->q.closed || !v->popups || v->q.popups >= MAX_POPUPS || (*url && !allowed(v, url))) return NULL;
    // `window.opener` needs a related view.
    View *child = popup_new(v, g_object_new(WEBKIT_TYPE_WEB_VIEW, "related-view", web, "user-content-manager",
        webkit_web_view_get_user_content_manager(web), "settings", webkit_web_view_get_settings(web), NULL), 600, 800);
    set_text(&child->origin, copy_of(v->origin));
    child->opener = v;
    g_signal_connect(child->web, "ready-to-show", G_CALLBACK(on_ready), child);
    return GTK_WIDGET(child->web);
}

// ---- Lifetime ----

// 0 when `ui` prefers Wayland, where a window cannot hold another program's.
uint32_t cw_engine(void) {
    const char *wayland = getenv("WAYLAND_DISPLAY");
    return wayland && *wayland ? 0 : 2;
}

static WebKitWebContext *context_of(uint32_t kind, const char *folder) {
    if (kind == KIND_OFFLINE) return webkit_web_context_new_ephemeral();
    // Two sessions over one folder would each keep their own cookies.
    for (View *v = views; v; v = v->next) if (!strcmp(v->folder, folder)) return g_object_ref(webkit_web_view_get_context(v->web));
    WebKitWebsiteDataManager *data = webkit_website_data_manager_new("base-data-directory", folder, "base-cache-directory", folder, NULL);
    char *jar = g_build_filename(folder, "cookies", NULL);
    webkit_cookie_manager_set_persistent_storage(webkit_website_data_manager_get_cookie_manager(data), jar, WEBKIT_COOKIE_PERSISTENT_STORAGE_TEXT);
    WebKitWebContext *context = webkit_web_context_new_with_website_data_manager(data);
    g_free(jar);
    g_object_unref(data);
    return context;
}

static void add_script(WebKitUserContentManager *manager, const uint8_t *source, size_t n, WebKitUserContentInjectedFrames frames, const char *world) {
    char *text = text_of(source, n);
    WebKitUserScript *script = world
        ? webkit_user_script_new_for_world(text, frames, WEBKIT_USER_SCRIPT_INJECT_AT_DOCUMENT_START, world, NULL, NULL)
        : webkit_user_script_new(text, frames, WEBKIT_USER_SCRIPT_INJECT_AT_DOCUMENT_START, NULL, NULL);
    webkit_user_content_manager_add_script(manager, script);
    webkit_user_script_unref(script);
    free(text);
}

uint64_t cw_open(uint64_t host, uint32_t kind, uint32_t restricted, TEXT_ARG(folder), TEXT_ARG(store), TEXT_ARG(origin),
                 TEXT_ARG(scope), TEXT_ARG(prefix), TEXT_ARG(links), TEXT_ARG(history)) {
    (void)store; (void)store_n;
    Window parent = start_gtk() ? window_of(host) : None;
    if (!parent) return 0;
    char *path = text_of(folder, folder_n);
    WebKitWebContext *context = context_of(kind, path);
    WebKitWebView *web = WEBKIT_WEB_VIEW(webkit_web_view_new_with_context(context));
    g_object_unref(context);

    View *v = view_new(host, (int)kind);
    v->restricted = restricted && kind == KIND_OFFLINE;
    v->popups = kind == KIND_PREVIEW && !prefix_n;
    if (kind != KIND_OFFLINE) set_text(&v->folder, path); else free(path);
    set_text(&v->origin, text_of(origin, origin_n));
    set_text(&v->scope_origin, text_of(scope, scope_n));
    set_text(&v->prefix, text_of(prefix, prefix_n));
    WebKitUserContentManager *manager = webkit_web_view_get_user_content_manager(web);
    if (kind == KIND_PREVIEW) {
        add_script(manager, history, history_n, WEBKIT_USER_CONTENT_INJECT_ALL_FRAMES, WORLD);
        // A world nothing is registered in is forgotten after each program, with the comment's state.
        add_script(manager, (const uint8_t *)"0", 1, WEBKIT_USER_CONTENT_INJECT_TOP_FRAME, COMMENT_WORLD);
    }
    if (v->popups) add_script(manager, links, links_n, WEBKIT_USER_CONTENT_INJECT_TOP_FRAME, NULL);
    WebKitSettings *settings = webkit_web_view_get_settings(web);
    webkit_settings_set_enable_developer_extras(settings, kind == KIND_PREVIEW);
    webkit_settings_set_javascript_can_open_windows_automatically(settings, !restricted && kind == KIND_SIDECAR);
    if (v->restricted) gtk_widget_set_has_tooltip(GTK_WIDGET(web), FALSE);

    // A whole GTK window keeps its own clock and input; it changes parent before it is ever shown.
    v->window = gtk_window_new(GTK_WINDOW_TOPLEVEL);
    gtk_window_set_decorated(GTK_WINDOW(v->window), FALSE);
    gtk_window_set_skip_taskbar_hint(GTK_WINDOW(v->window), TRUE);
    gtk_window_set_skip_pager_hint(GTK_WINDOW(v->window), TRUE);
    gtk_window_set_default_size(GTK_WINDOW(v->window), 1, 1);
    gtk_container_add(GTK_CONTAINER(v->window), GTK_WIDGET(web));
    connect(v, web);
    gtk_widget_realize(v->window);
    if (!attach(v, parent)) { cw_close(ID(v)); return 0; }
    gtk_widget_show(GTK_WIDGET(web));
    push(&v->q, EV_CREATED, FLAG_OK, 0, NULL, NULL);
    arm();
    return ID(v);
}

static void stop_drawing(View *v) {
    if (v->parked) {
        v->parked = false;
        gtk_widget_hide(v->window);
        move(v, v->x, v->y);
    }
    if (!v->drawing) return;
    g_object_ref(v->web);
    gtk_container_remove(GTK_CONTAINER(v->drawing), GTK_WIDGET(v->web));
    gtk_container_add(GTK_CONTAINER(v->window), GTK_WIDGET(v->web));
    g_object_unref(v->web);
    gtk_widget_destroy(v->drawing);
    v->drawing = NULL;
}

void cw_close(uint64_t view) {
    View *v = VIEW(view);
    queue_close(&v->q, cw_close);
    // Popups their page has not finished opening.
    for (View *other = views; other;) {
        if (other->opener == v) { other->opener = NULL; cw_close(ID(other)); other = views; }
        else other = other->next;
    }
    // The `ui` window may already have taken this one with it.
    gdk_x11_display_error_trap_push(gdk_display_get_default());
    stop_drawing(v);
    g_signal_handler_disconnect(webkit_web_view_get_context(v->web), v->downloads);
    g_signal_handlers_disconnect_by_data(v->web, v);
    g_signal_handlers_disconnect_by_data(v->window, v);
    webkit_web_view_stop_loading(v->web);
    for (int i = 0; i < 3; i++) g_clear_object(&v->kept[i]);
    v->web = NULL;
    gtk_widget_destroy(v->window);
    gdk_x11_display_error_trap_pop_ignored(gdk_display_get_default());
    for (View **slot = &views; *slot; slot = &(*slot)->next) if (*slot == v) { *slot = v->next; break; }
    unref(v);
    arm();
}

uint32_t cw_next(uint64_t view, EventHead *head) {
    View *v = VIEW(view);
    if (!v->q.first) {
        turn();
        // An address the page repeats changes the history without a word.
        if (v->web && flags_of(v) != v->seen) report(v, EV_HISTORY, 0, NULL);
        arm();
    }
    return queue_head(&v->q, head);
}

void cw_take(uint64_t view, uint8_t *a, size_t a_n, uint8_t *b, size_t b_n) { queue_take(&VIEW(view)->q, a, a_n, b, b_n); }

void cw_wake(uint64_t view) { blood_ui_post_event(VIEW(view)->q.host, 1, 0, 0, 0); }

static void on_cookie(GObject *manager, GAsyncResult *result, void *data) {
    View *v = data;
    webkit_cookie_manager_add_cookie_finish(WEBKIT_COOKIE_MANAGER(manager), result, NULL);
    if (--v->cookies == 0 && v->waiting && v->web) {
        webkit_web_view_load_uri(v->web, v->waiting);
        set_text(&v->waiting, NULL);
    }
    unref(v);
}

void cw_cookie(uint64_t view, TEXT_ARG(name), TEXT_ARG(value), TEXT_ARG(domain), TEXT_ARG(path), uint32_t secure, uint32_t http_only) {
    View *v = VIEW(view);
    char *n = text_of(name, name_n), *s = text_of(value, value_n), *d = text_of(domain, domain_n), *p = text_of(path, path_n);
    SoupCookie *cookie = soup_cookie_new(n, s, d, p, -1);
    free(n); free(s); free(d); free(p);
    if (!cookie) return;
    soup_cookie_set_secure(cookie, secure != 0);
    soup_cookie_set_http_only(cookie, http_only != 0);
    v->cookies++;
    v->refs++;
    WebKitWebsiteDataManager *data = webkit_web_view_get_website_data_manager(v->web);
    webkit_cookie_manager_add_cookie(webkit_website_data_manager_get_cookie_manager(data), cookie, NULL, on_cookie, v);
    soup_cookie_free(cookie);
}

// ---- Placement ----

uint32_t cw_parent(uint64_t view, uint64_t host) {
    View *v = VIEW(view);
    Window parent = v->popup ? None : window_of(host);
    if (!parent) return 0;
    stop_drawing(v);
    if (!attach(v, parent)) return 0;
    v->q.host = host;
    arm();
    return 1;
}

static void apply_zoom(View *v) { webkit_web_view_set_zoom_level(v->web, v->zoom * v->fit); }

uint32_t cw_bounds(uint64_t view, int32_t x, int32_t y, uint32_t w, uint32_t h, double scale) {
    View *v = VIEW(view);
    if (v->popup) return 0;
    stop_drawing(v);
    v->x = x; v->y = y;
    move(v, x, y);
    int whole = gtk_widget_get_scale_factor(v->window), width = MAX((int)w / whole, 1), height = MAX((int)h / whole, 1);
    gtk_widget_set_size_request(GTK_WIDGET(v->web), width, height);
    gtk_window_resize(GTK_WINDOW(v->window), width, height);
    v->fit = scale / whole;
    apply_zoom(v);
    arm();
    return 1;
}

uint32_t cw_visible(uint64_t view, uint32_t visible, uint32_t on_screen) {
    View *v = VIEW(view);
    v->on_screen = on_screen != 0;
    v->visible = visible != 0;
    if (visible) stop_drawing(v);
    // `cw_popup_show` shows a popup.
    if (visible && !v->popup) {
        gtk_widget_show_all(v->window);
        move(v, v->x, v->y);
    } else if (!visible && !v->parked) gtk_widget_hide(v->window);
    arm();
    return 1;
}

// A page draws, and takes the pointer, only in a mapped window.
void cw_hidden(uint64_t view, uint32_t draw) {
    View *v = VIEW(view);
    if (!draw) stop_drawing(v);
    else if (gtk_widget_get_visible(v->window) || v->drawing || v->q.closed) {}
    else if (v->popup) {
        int w, h;
        gtk_window_get_default_size(GTK_WINDOW(v->window), &w, &h);
        v->drawing = gtk_offscreen_window_new();
        gtk_window_set_default_size(GTK_WINDOW(v->drawing), w, h);
        g_object_ref(v->web);
        gtk_container_remove(GTK_CONTAINER(v->window), GTK_WIDGET(v->web));
        gtk_container_add(GTK_CONTAINER(v->drawing), GTK_WIDGET(v->web));
        g_object_unref(v->web);
        gtk_widget_show_all(v->drawing);
    } else {
        v->parked = true;
        gtk_window_set_focus_on_map(GTK_WINDOW(v->window), FALSE);
        move(v, -16384, 0);
        gtk_widget_show_all(v->window);
        move(v, -16384, 0);
        gtk_window_set_focus_on_map(GTK_WINDOW(v->window), TRUE);
    }
    arm();
}

uint32_t cw_zoom(uint64_t view, double zoom) {
    View *v = VIEW(view);
    v->zoom = zoom;
    apply_zoom(v);
    arm();
    return 1;
}

void cw_identity(uint64_t view, TEXT_ARG(agent), uint32_t reload) {
    View *v = VIEW(view);
    char *text = text_of(agent, agent_n);
    webkit_settings_set_user_agent(webkit_web_view_get_settings(v->web), agent_n ? text : NULL);
    free(text);
    if (reload) webkit_web_view_reload(v->web);
    arm();
}

// ---- Navigation ----

uint32_t cw_navigate(uint64_t view, TEXT_ARG(url)) {
    View *v = VIEW(view);
    char *target = text_of(url, url_n);
    set_text(&v->origin, origin_of(target));
    if (v->cookies) set_text(&v->waiting, target);
    else {
        webkit_web_view_load_uri(v->web, target);
        free(target);
    }
    arm();
    return 1;
}

uint32_t cw_html(uint64_t view, TEXT_ARG(html)) {
    View *v = VIEW(view);
    char *text = text_of(html, html_n);
    v->offline_load = true;
    webkit_web_view_load_html(v->web, text, NULL);
    free(text);
    arm();
    return 1;
}

uint32_t cw_command(uint64_t view, uint32_t command) {
    WebKitWebView *web = VIEW(view)->web;
    if (command == 1) webkit_web_view_go_back(web);
    else if (command == 2) webkit_web_view_go_forward(web);
    else webkit_web_view_reload(web);
    arm();
    return 1;
}

static WebKitBackForwardListItem *item_at(View *v, int offset) {
    return webkit_back_forward_list_get_nth_item(webkit_web_view_get_back_forward_list(v->web), offset);
}

void cw_history(uint64_t view, uint32_t keep, uint64_t *items, size_t n) {
    View *v = VIEW(view);
    for (size_t i = 0; i < n && i < 3; i++) {
        WebKitBackForwardListItem *item = item_at(v, (int)i - 1);
        items[i] = (uint64_t)(uintptr_t)item;
        if (keep) g_set_object(&v->kept[i], item);
    }
}

uint32_t cw_traverse(uint64_t view, uint32_t forward) {
    View *v = VIEW(view);
    WebKitBackForwardListItem *item = item_at(v, forward ? 1 : -1);
    if (item) webkit_web_view_go_to_back_forward_list_item(v->web, item);
    arm();
    return item != NULL;
}

// 0 is the page's title, 2 the current history item's address.
uint64_t cw_text(uint64_t view, uint32_t what, uint8_t *out, size_t out_n) {
    View *v = VIEW(view);
    WebKitBackForwardListItem *item = what == 2 ? item_at(v, 0) : NULL;
    const char *text = item ? webkit_back_forward_list_item_get_uri(item) : what == 0 ? webkit_web_view_get_title(v->web) : NULL;
    size_t n = text ? strlen(text) : 0;
    if (n) memcpy(out, text, MIN(n, out_n));
    return n;
}

// ---- The agent's steps ----

typedef struct { View *view; uint64_t id; } Call;

static Call *call_new(View *v, uint64_t id) {
    Call *call = malloc(sizeof *call);
    if (!call) abort();
    *call = (Call){ v, id };
    v->refs++;
    return call;
}

// `text` is owned; NULL is a failure.
static void answer(Call *call, char *text) {
    if (call->id) push(&call->view->q, EV_REPLY, text ? FLAG_OK : 0, call->id, text, NULL); else free(text);
    unref(call->view);
    free(call);
}

static void on_script(GObject *web, GAsyncResult *result, void *data) {
    JSCValue *value = webkit_web_view_evaluate_javascript_finish(WEBKIT_WEB_VIEW(web), result, NULL);
    char *text = value && jsc_value_is_string(value) ? jsc_value_to_string(value) : NULL;
    answer(data, text ? copy_of(text) : NULL);
    g_free(text);
    g_clear_object(&value);
}

// World 0 is the automation's, 1 the comments'. The program returns a string.
uint32_t cw_script(uint64_t view, uint64_t id, uint32_t world, TEXT_ARG(source)) {
    View *v = VIEW(view);
    webkit_web_view_evaluate_javascript(v->web, (const char *)source, (gssize)source_n, world ? COMMENT_WORLD : WORLD,
                                        NULL, NULL, on_script, call_new(v, id));
    arm();
    return 1;
}

static cairo_status_t append(void *bytes, const unsigned char *data, unsigned int n) {
    g_byte_array_append(bytes, data, n);
    return CAIRO_STATUS_SUCCESS;
}

static void on_snapshot(GObject *web, GAsyncResult *result, void *data) {
    cairo_surface_t *surface = webkit_web_view_get_snapshot_finish(WEBKIT_WEB_VIEW(web), result, NULL);
    GByteArray *png = g_byte_array_new();
    char *reply = NULL;
    if (surface && cairo_surface_write_to_png_stream(surface, append, png) == CAIRO_STATUS_SUCCESS) {
        char *text = g_base64_encode(png->data, png->len), *json = g_strdup_printf("{\"data\":\"%s\"}", text);
        reply = copy_of(json);
        g_free(json); g_free(text);
    }
    g_byte_array_unref(png);
    if (surface) cairo_surface_destroy(surface);
    answer(data, reply);
}

uint32_t cw_capture(uint64_t view, uint64_t id) {
    View *v = VIEW(view);
    webkit_web_view_get_snapshot(v->web, WEBKIT_SNAPSHOT_REGION_VISIBLE, WEBKIT_SNAPSHOT_OPTIONS_NONE, NULL, on_snapshot, call_new(v, id));
    arm();
    return 1;
}

// WebKitGTK turns a wheel's ticks into pixels by this step.
static double ticks(double pixels, int extent) {
    double step = 1;
    while ((step + 1) * (step + 1) * (step + 1) <= (double)extent * extent) step++; // floor(extent^(2/3))
    return pixels / step;
}

// To the view's own signal: GTK's queue would look for the window under the real pointer.
static bool send_input(View *v, uint32_t action, double x, double y, double dx, double dy) {
    enum { MOVE, DRAG, DOWN, UP, WHEEL };
    GdkWindow *window = gtk_widget_get_window(GTK_WIDGET(v->web));
    GdkDevice *device = gdk_seat_get_pointer(gdk_display_get_default_seat(gdk_display_get_default()));
    if (!window || !device) return false;
    double zoom = v->zoom * v->fit;
    int left, top;
    gdk_window_get_origin(window, &left, &top);
    x *= zoom; y *= zoom;
    guint32 time = (guint32)(g_get_monotonic_time() / 1000);
    GdkEvent *event = gdk_event_new(action == WHEEL ? GDK_SCROLL : action == DOWN ? GDK_BUTTON_PRESS : action == UP ? GDK_BUTTON_RELEASE : GDK_MOTION_NOTIFY);
    event->any.window = g_object_ref(window);
    gdk_event_set_device(event, device);
    gdk_event_set_source_device(event, device);
    const char *signal;
    if (action == WHEEL) {
        GdkEventScroll *e = &event->scroll;
        e->x = x; e->y = y; e->x_root = x + left; e->y_root = y + top; e->time = time;
        e->direction = GDK_SCROLL_SMOOTH;
        e->delta_x = ticks(dx * zoom, gtk_widget_get_allocated_width(GTK_WIDGET(v->web)));
        e->delta_y = ticks(dy * zoom, gtk_widget_get_allocated_height(GTK_WIDGET(v->web)));
        signal = "scroll-event";
    } else if (action == DOWN || action == UP) {
        GdkEventButton *e = &event->button;
        e->x = x; e->y = y; e->x_root = x + left; e->y_root = y + top; e->time = time;
        e->button = 1;
        e->state = action == UP ? GDK_BUTTON1_MASK : 0;
        signal = action == UP ? "button-release-event" : "button-press-event";
    } else {
        GdkEventMotion *e = &event->motion;
        e->x = x; e->y = y; e->x_root = x + left; e->y_root = y + top; e->time = time;
        e->state = action == DRAG ? GDK_BUTTON1_MASK : 0;
        signal = "motion-notify-event";
    }
    gboolean handled;
    g_signal_emit_by_name(v->web, signal, event, &handled);
    gdk_event_free(event);
    return true;
}

// `action` is an `INPUT_*` of `webkit.blood`.
uint32_t cw_input(uint64_t view, uint32_t action, double x, double y, double dx, double dy) {
    enum { DOWN = 2, CLICK = 5 };
    View *v = VIEW(view);
    bool before = v->agent;
    if (action == DOWN || action == CLICK) v->agent = true;
    bool ok = action >= CLICK || send_input(v, action, x, y, dx, dy);
    if (!ok) v->agent = before;
    arm();
    return ok;
}

// ---- Popups the application asks for ----

uint32_t cw_popup_show(uint64_t view, uint32_t how) {
    View *v = VIEW(view);
    if (!v->popup || v->q.closed) return 0;
    stop_drawing(v);
    gtk_window_set_focus_on_map(GTK_WINDOW(v->window), how != 0);
    gtk_widget_show_all(v->window);
    if (how) gtk_window_present(GTK_WINDOW(v->window));
    arm();
    return 1;
}

uint64_t cw_popup(uint64_t view, TEXT_ARG(origin), uint32_t focus) {
    View *opener = VIEW(view);
    if (!opener->popups) return 0;
    WebKitWebView *web = g_object_new(WEBKIT_TYPE_WEB_VIEW, "web-context", webkit_web_view_get_context(opener->web), "user-content-manager",
                                      webkit_web_view_get_user_content_manager(opener->web), NULL);
    webkit_settings_set_enable_developer_extras(webkit_web_view_get_settings(web), TRUE);
    webkit_settings_set_javascript_can_open_windows_automatically(webkit_web_view_get_settings(web), FALSE);
    View *v = popup_new(opener, web, 960, 720);
    set_text(&v->origin, text_of(origin, origin_n));
    v->visible = v->on_screen = true;
    push(&v->q, EV_CREATED, FLAG_OK, 0, NULL, NULL);
    cw_popup_show(ID(v), focus);
    return ID(v);
}

void cw_names(uint64_t view, TEXT_ARG(relay), TEXT_ARG(logical)) {
    set_text(&VIEW(view)->relay, text_of(relay, relay_n));
    set_text(&VIEW(view)->logical, text_of(logical, logical_n));
}

// Only the DevTools engine and Windows have these.
uint32_t cw_call(uint64_t, uint64_t, const uint8_t *, size_t, const uint8_t *, size_t, const uint8_t *, size_t) { return 0; }
void cw_listen(uint64_t, const uint8_t *, size_t) {}
uint32_t cw_own(uint64_t, uint64_t) { return 0; }
uint64_t cw_process_start(void) { return 0; }
