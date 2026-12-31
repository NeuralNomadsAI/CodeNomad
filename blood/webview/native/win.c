// WebView2 in a child of the `ui` window. `ui` composes above its children and clears to transparent, so
// the page shows through a slot the application leaves unpainted, and menus still draw over it.
#include "webview2.h"
#include "host.h"
#include <commctrl.h>
#include <stdio.h>

void *blood_win_hwnd_for_host(uint64_t host);

typedef struct View {
    int refs, kind, queued_popups;
    bool restricted, popups, closed, on_screen, offline_load;
    uint64_t host, navigation;
    HWND parent, window; // `window` is this view's own when it is a popup.
    void *env, *controller, *web;
    void *request, *deferral; // The site's request for this popup, until it is answered.
    char *origin, *scope_origin, *prefix;
    wchar_t *links;
    Event *first, *last;
} View;

// ---- Text ----

static wchar_t *wide_n(const char *s, size_t n) {
    int len = MultiByteToWideChar(CP_UTF8, 0, s, (int)n, NULL, 0);
    wchar_t *out = malloc(((size_t)len + 1) * sizeof *out);
    if (!out) abort();
    if (n) MultiByteToWideChar(CP_UTF8, 0, s, (int)n, out, len);
    out[len] = 0;
    return out;
}

static wchar_t *wide(const uint8_t *s, size_t n) { return wide_n((const char *)s, n); }

static char *narrow(const wchar_t *s) {
    int len = s ? WideCharToMultiByte(CP_UTF8, 0, s, -1, NULL, 0, NULL, NULL) : 0;
    if (len <= 0) return copy_of("");
    char *out = malloc((size_t)len);
    if (!out) abort();
    WideCharToMultiByte(CP_UTF8, 0, s, -1, out, len, NULL, NULL);
    return out;
}

// A string the engine returned.
static char *taken(HRESULT hr, LPWSTR s) {
    char *out = narrow(SUCCEEDED(hr) ? s : NULL);
    if (SUCCEEDED(hr)) CoTaskMemFree(s);
    return out;
}

#define GET(call, self) ({ LPWSTR s_ = NULL; HRESULT hr_ = call(self, &s_); taken(hr_, s_); })

// ---- COM ----

static void com_retain(void *o) { if (o) ((IUnknown *)o)->lpVtbl->AddRef(o); }
static void com_release(void *o) { if (o) ((IUnknown *)o)->lpVtbl->Release(o); }

static void *com_as(void *o, const IID *iid) {
    void *out = NULL;
    return o && SUCCEEDED(((IUnknown *)o)->lpVtbl->QueryInterface(o, iid, &out)) ? out : NULL;
}

static void view_release(View *v) {
    if (--v->refs) return;
    free(v->origin); free(v->scope_origin); free(v->prefix); free(v->links);
    free(v);
}

static void push(View *v, uint32_t kind, uint32_t flags, uint64_t id, char *a, char *b) {
    if (v->closed) { free(a); free(b); return; }
    Event *e = calloc(1, sizeof *e);
    if (!e) abort();
    *e = (Event){ .kind = kind, .flags = flags, .id = id, .a = a, .b = b };
    bool wake = !v->first;
    if (v->last) v->last->next = e; else v->first = e;
    v->last = e;
    if (wake) blood_ui_post_event(v->host, 1, 0, 0, 0);
}

// Every handler and completion is this object: they all take two pointer-sized arguments.
typedef struct Handler Handler;
typedef HRESULT (*Run)(View *v, Handler *h, void *a, void *b);
struct Handler {
    void **table;
    LONG refs;
    const IID *iid;
    Run run;
    View *view;
    uint64_t id;  // The call to answer, or 0.
    char *name;   // The protocol event.
    bool ran;
};

static HRESULT STDMETHODCALLTYPE handler_query(void *self, const IID *iid, void **out) {
    Handler *h = self;
    bool known = IsEqualIID(iid, &IID_IUnknown) || IsEqualIID(iid, h->iid);
    *out = known ? self : NULL;
    if (known) InterlockedIncrement(&h->refs);
    return known ? S_OK : E_NOINTERFACE;
}

static ULONG STDMETHODCALLTYPE handler_retain(void *self) { return (ULONG)InterlockedIncrement(&((Handler *)self)->refs); }

static ULONG STDMETHODCALLTYPE handler_release(void *self) {
    Handler *h = self;
    LONG left = InterlockedDecrement(&h->refs);
    if (left) return (ULONG)left;
    // The engine dropped the call: its caller still gets an answer.
    if (h->id && !h->ran) push(h->view, EV_REPLY, 0, h->id, NULL, NULL);
    view_release(h->view);
    free(h->name);
    free(h);
    return 0;
}

static HRESULT STDMETHODCALLTYPE handler_invoke(void *self, void *a, void *b) {
    Handler *h = self;
    h->ran = true;
    return h->run(h->view, h, a, b);
}

static Handler *handler(View *v, const IID *iid, Run run) {
    static void *table[] = { handler_query, handler_retain, handler_release, handler_invoke };
    Handler *h = calloc(1, sizeof *h);
    if (!h) abort();
    *h = (Handler){ .table = table, .refs = 1, .iid = iid, .run = run, .view = v };
    v->refs++;
    return h;
}

// Registers `run` for an event of `self`.
#define ON(add, self, iid, run) do { \
        Handler *h_ = handler(v, &iid, run); INT64 token_; (void)add(self, h_, &token_); handler_release(h_); \
    } while (0)

// ---- Lifetime ----

static void answer(View *v) {
    if (v->deferral) wvDeferral_Complete(v->deferral);
    com_release(v->deferral); com_release(v->request);
    v->deferral = v->request = NULL;
}

static void view_close(View *v);

static void drop_events(View *v) {
    for (Event *e = v->first, *next; e; e = next) {
        next = e->next;
        if (e->kind == EV_POPUP) view_close((View *)(uintptr_t)e->id);
        free(e->a); free(e->b); free(e);
    }
    v->first = v->last = NULL;
    v->queued_popups = 0;
}

static void close_controller(void *controller) {
    if (!controller) return;
    wvController_put_IsVisible(controller, FALSE);
    wvController_Close(controller);
    com_release(controller);
}

// Ends the page. The view stays until `cw_close`, so the application can learn that it ended.
static void view_shut(View *v) {
    void *controller = v->controller, *web = v->web, *env = v->env;
    v->controller = v->web = v->env = NULL;
    answer(v);
    com_release(web);
    close_controller(controller);
    com_release(env);
}

static void view_close(View *v) {
    if (v->closed) return;
    v->closed = true;
    drop_events(v);
    view_shut(v);
    if (v->window) DestroyWindow(v->window);
    view_release(v);
}

static View *view_new(const View *like, const char *origin) {
    View *v = calloc(1, sizeof *v);
    if (!v) abort();
    v->refs = 1;
    v->origin = copy_of(origin);
    v->scope_origin = copy_of(""); v->prefix = copy_of("");
    if (like) {
        v->host = like->host; v->parent = like->parent;
        v->restricted = like->restricted; v->popups = like->popups;
        v->links = like->links ? _wcsdup(like->links) : NULL;
        v->env = like->env;
        com_retain(v->env);
    }
    return v;
}

// ---- What the engine reports ----

static uint32_t history(void *web) {
    BOOL back = FALSE, forward = FALSE;
    wv_get_CanGoBack(web, &back);
    wv_get_CanGoForward(web, &forward);
    return (back ? F_BACK : 0) | (forward ? F_FORWARD : 0);
}

static bool page_allows(View *v, const char *url) {
    return *v->prefix ? allows(false, url, v->scope_origin, v->prefix) : allows(false, url, v->origin, "");
}

static HRESULT on_starting(View *v, Handler *, void *, void *args) {
    char *url = GET(wvNavigationStartingEventArgs_get_Uri, args);
    bool ok = false;
    if (v->closed) {
    } else if (v->kind == KIND_OFFLINE) {
        ok = v->offline_load && (!_stricmp(url, "about:blank") || !strncmp(url, "data:text/html", 14));
        if (ok) v->offline_load = false;
        else push(v, EV_BLOCKED, 0, 0, NULL, NULL);
    } else if ((ok = page_allows(v, url))) {
        char *origin = origin_of(url);
        if (*origin) set_text(&v->origin, origin); else free(origin);
        // A redirect has the identifier of the navigation it continues.
        UINT64 id = 0;
        if (SUCCEEDED(wvNavigationStartingEventArgs_get_NavigationId(args, &id)) && id != v->navigation) {
            v->navigation = id;
            push(v, EV_STARTING, 0, id, copy_of(url), NULL);
        }
    }
    if (!ok) wvNavigationStartingEventArgs_put_Cancel(args, TRUE);
    free(url);
    return S_OK;
}

static HRESULT on_source(View *v, Handler *, void *web, void *) {
    push(v, EV_SOURCE, history(web), 0, GET(wv_get_Source, web), NULL);
    return S_OK;
}

static HRESULT on_completed(View *v, Handler *, void *web, void *args) {
    UINT64 id = 0;
    BOOL ok = FALSE;
    wvNavigationCompletedEventArgs_get_NavigationId(args, &id);
    wvNavigationCompletedEventArgs_get_IsSuccess(args, &ok);
    if (id == v->navigation) push(v, EV_COMPLETED, history(web) | (ok ? F_OK : 0), id, NULL, NULL);
    return S_OK;
}

static HRESULT on_history(View *v, Handler *, void *web, void *) {
    push(v, EV_HISTORY, history(web), 0, NULL, NULL);
    return S_OK;
}

static HRESULT on_permission(View *v, Handler *, void *, void *args) {
    enum { DEFAULT = 0, DENY = 2 };
    int kind = 0;
    wvPermissionRequestedEventArgs_get_PermissionKind(args, &kind);
    // The kinds a browser asks the person about itself, or grants without risk.
    bool ask = !v->closed && !v->restricted && kind >= 5 && kind <= 13;
    return wvPermissionRequestedEventArgs_put_State(args, ask ? DEFAULT : DENY);
}

static HRESULT on_download(View *v, Handler *, void *, void *args) {
    void *op = NULL;
    bool ok = false;
    if (!v->closed && v->kind != KIND_OFFLINE && SUCCEEDED(wvDownloadStartingEventArgs_get_DownloadOperation(args, &op))) {
        char *url = GET(wvDownloadOperation_get_Uri, op);
        ok = allows(true, url, v->origin, "");
        free(url);
        com_release(op);
    }
    if (!ok) {
        wvDownloadStartingEventArgs_put_Cancel(args, TRUE);
        wvDownloadStartingEventArgs_put_Handled(args, TRUE);
    }
    return S_OK;
}

// The offline document says when the reader follows one of its links.
static HRESULT on_message(View *v, Handler *, void *, void *args) {
    char *text = GET(wvWebMessageReceivedEventArgs_TryGetWebMessageAsString, args);
    if (!strcmp(text, "codenomad-preview:leaving")) push(v, EV_BLOCKED, 0, 0, NULL, NULL);
    free(text);
    return S_OK;
}

static HRESULT on_reply(View *v, Handler *h, void *hr, void *result) {
    if (h->id) push(v, EV_REPLY, SUCCEEDED((HRESULT)(intptr_t)hr) ? F_OK : 0, h->id, narrow(result), NULL);
    return S_OK;
}

static HRESULT on_protocol(View *v, Handler *h, void *, void *args) {
    char *params = GET(wvDevToolsProtocolEventReceivedEventArgs_get_ParameterObjectAsJson, args);
    if (!strcmp(h->name, "Target.attachedToTarget")) {
        // The new frame waits for the calls this makes.
        if (v->web) cn_webview_attached((uint64_t)(uintptr_t)v, (const uint8_t *)params, strlen(params));
        free(params);
        return S_OK;
    }
    void *args2 = com_as(args, &IID_wvDevToolsProtocolEventReceivedEventArgs2);
    char *session = args2 ? GET(wvDevToolsProtocolEventReceivedEventArgs2_get_SessionId, args2) : copy_of("");
    com_release(args2);
    size_t name = strlen(h->name), tail = strlen(session);
    char *both = malloc(name + tail + 1);
    if (!both) abort();
    memcpy(both, h->name, name);
    memcpy(both + name, session, tail + 1);
    free(session);
    push(v, EV_PROTOCOL, 0, tail, both, params);
    return S_OK;
}

static HRESULT on_title(View *v, Handler *, void *web, void *) {
    LPWSTR title = NULL;
    if (v->window && SUCCEEDED(wv_get_DocumentTitle(web, &title)) && title) {
        if (*title) SetWindowTextW(v->window, title);
        CoTaskMemFree(title);
    }
    return S_OK;
}

static HRESULT on_close_requested(View *v, Handler *, void *, void *) {
    if (v->window) DestroyWindow(v->window);
    return S_OK;
}

static void popup_requested(View *opener, void *args);

static HRESULT on_new_window(View *v, Handler *, void *web, void *args) {
    wvNewWindowRequestedEventArgs_put_Handled(args, TRUE);
    BOOL person = FALSE;
    wvNewWindowRequestedEventArgs_get_IsUserInitiated(args, &person);
    if (!person || v->closed || v->kind == KIND_OFFLINE) return S_OK;
    LPWSTR raw = NULL;
    if (FAILED(wvNewWindowRequestedEventArgs_get_Uri(args, &raw))) return S_OK;
    char *url = narrow(raw);
    if (page_allows(v, url)) {
        // The event has no method or body: navigating here would turn a form's POST into an empty GET.
        if (v->popups) popup_requested(v, args);
        else wv_Navigate(web, raw);
    }
    CoTaskMemFree(raw);
    free(url);
    return S_OK;
}

// ---- Creation ----

static void configure(View *v) {
    void *settings = NULL;
    if (FAILED(wv_get_Settings(v->web, &settings))) return;
    bool locked = v->kind == KIND_OFFLINE && v->restricted;
    wvSettings_put_IsStatusBarEnabled(settings, !locked);
    wvSettings_put_AreDevToolsEnabled(settings, v->kind == KIND_PREVIEW);
    if (locked) {
        wvSettings_put_AreDefaultContextMenusEnabled(settings, FALSE);
        wvSettings_put_AreDefaultScriptDialogsEnabled(settings, FALSE);
        wvSettings_put_IsBuiltInErrorPageEnabled(settings, FALSE);
        void *s4 = com_as(settings, &IID_wvSettings4), *s3 = com_as(settings, &IID_wvSettings3);
        if (s4) {
            wvSettings4_put_IsPasswordAutosaveEnabled(s4, FALSE);
            wvSettings4_put_IsGeneralAutofillEnabled(s4, FALSE);
        }
        if (s3) wvSettings3_put_AreBrowserAcceleratorKeysEnabled(s3, FALSE);
        com_release(s4); com_release(s3);
    }
    com_release(settings);
}

static void observe(View *v) {
    void *web = v->web;
    ON(wv_add_PermissionRequested, web, IID_wvPermissionRequestedEventHandler, on_permission);
    ON(wv_add_NavigationStarting, web, IID_wvNavigationStartingEventHandler, on_starting);
    ON(wv_add_SourceChanged, web, IID_wvSourceChangedEventHandler, on_source);
    ON(wv_add_NavigationCompleted, web, IID_wvNavigationCompletedEventHandler, on_completed);
    ON(wv_add_HistoryChanged, web, IID_wvHistoryChangedEventHandler, on_history);
    ON(wv_add_NewWindowRequested, web, IID_wvNewWindowRequestedEventHandler, on_new_window);
    if (v->kind == KIND_OFFLINE) ON(wv_add_WebMessageReceived, web, IID_wvWebMessageReceivedEventHandler, on_message);
    if (v->window) {
        ON(wv_add_DocumentTitleChanged, web, IID_wvDocumentTitleChangedEventHandler, on_title);
        ON(wv_add_WindowCloseRequested, web, IID_wvWindowCloseRequestedEventHandler, on_close_requested);
    }
    void *web4 = com_as(web, &IID_wv_4);
    if (web4) ON(wv_4_add_DownloadStarting, web4, IID_wvDownloadStartingEventHandler, on_download);
    com_release(web4);
}

static void fill_window(View *v) {
    RECT r;
    if (v->window && v->controller && GetClientRect(v->window, &r)) {
        r.right = max(r.right, 1); r.bottom = max(r.bottom, 1);
        wvController_put_Bounds(v->controller, r);
    }
}

static HRESULT on_ready(View *v, Handler *, void *, void *) {
    if (!v->web) return S_OK;
    if (v->request && FAILED(wvNewWindowRequestedEventArgs_put_NewWindow(v->request, v->web))) {
        DestroyWindow(v->window);
        return S_OK;
    }
    answer(v);
    push(v, EV_CREATED, F_OK, 0, NULL, NULL);
    return S_OK;
}

static HRESULT on_controller(View *v, Handler *, void *hr, void *controller) {
    com_retain(controller);
    if (v->closed || !v->env) { close_controller(controller); return S_OK; }
    void *web = NULL;
    if (FAILED((HRESULT)(intptr_t)hr) || !controller || FAILED(wvController_get_CoreWebView2(controller, &web))) {
        close_controller(controller);
        answer(v);
        push(v, EV_CREATED, 0, 0, NULL, NULL);
        return S_OK;
    }
    v->controller = controller;
    v->web = web;
    wvController_put_IsVisible(controller, FALSE);
    configure(v);
    observe(v);
    fill_window(v);
    if (v->kind == KIND_PREVIEW) cn_webview_created((uint64_t)(uintptr_t)v);
    if (v->links) {
        // Ordinary links must be handled before the first page or `put_NewWindow`.
        Handler *h = handler(v, &IID_wvAddScriptToExecuteOnDocumentCreatedCompletedHandler, on_ready);
        HRESULT added = wv_AddScriptToExecuteOnDocumentCreated(web, v->links, h);
        handler_release(h);
        if (SUCCEEDED(added)) return S_OK;
    }
    return on_ready(v, NULL, NULL, NULL);
}

static bool create_controller(View *v) {
    HWND parent = v->window ? v->window : v->parent;
    Handler *h = handler(v, &IID_wvCreateCoreWebView2ControllerCompletedHandler, on_controller);
    HRESULT hr = E_FAIL;
    if (v->kind == KIND_OFFLINE) {
        void *env10 = com_as(v->env, &IID_wvEnvironment10), *options = NULL;
        if (env10 && SUCCEEDED(wvEnvironment10_CreateCoreWebView2ControllerOptions(env10, &options))) {
            wvControllerOptions_put_IsInPrivateModeEnabled(options, TRUE);
            hr = wvEnvironment10_CreateCoreWebView2ControllerWithOptions(env10, parent, options, h);
            com_release(options);
        } else hr = wvEnvironment_CreateCoreWebView2Controller(v->env, parent, h);
        com_release(env10);
    } else hr = wvEnvironment_CreateCoreWebView2Controller(v->env, parent, h);
    handler_release(h);
    return SUCCEEDED(hr);
}

static HRESULT on_environment(View *v, Handler *, void *hr, void *env) {
    if (v->closed) return S_OK;
    if (SUCCEEDED((HRESULT)(intptr_t)hr) && env) {
        com_retain(env);
        v->env = env;
        if (create_controller(v)) return S_OK;
    }
    push(v, EV_CREATED, 0, 0, NULL, NULL);
    return S_OK;
}

// The options Tauri gives. Two applications on one user data folder must agree on all of them, or the
// second fails with 0x8007139F.
static HRESULT STDMETHODCALLTYPE options_query(void *self, const IID *iid, void **out) {
    bool known = IsEqualIID(iid, &IID_IUnknown) || IsEqualIID(iid, &IID_wvEnvironmentOptions);
    *out = known ? self : NULL;
    return known ? S_OK : E_NOINTERFACE;
}
static ULONG STDMETHODCALLTYPE options_count(void *) { return 1; }
static HRESULT option_text(LPWSTR *out, const wchar_t *s) {
    size_t n = (wcslen(s) + 1) * sizeof *s;
    if (!(*out = CoTaskMemAlloc(n))) return E_OUTOFMEMORY;
    memcpy(*out, s, n);
    return S_OK;
}
static HRESULT STDMETHODCALLTYPE options_arguments(void *, LPWSTR *out) {
    return option_text(out, L"--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --autoplay-policy=no-user-gesture-required");
}
static HRESULT STDMETHODCALLTYPE options_language(void *, LPWSTR *out) {
    wchar_t name[LOCALE_NAME_MAX_LENGTH] = L"";
    LCIDToLocaleName(GetUserDefaultUILanguage(), name, LOCALE_NAME_MAX_LENGTH, LOCALE_ALLOW_NEUTRAL_NAMES);
    return option_text(out, name);
}
static HRESULT STDMETHODCALLTYPE options_version(void *, LPWSTR *out) { return option_text(out, L"145.0.3800.47"); }
static HRESULT STDMETHODCALLTYPE options_sign_on(void *, BOOL *out) { *out = FALSE; return S_OK; }
static HRESULT STDMETHODCALLTYPE options_put(void *, void *) { return E_NOTIMPL; }

static void *const OPTIONS_TABLE[] = {
    options_query, options_count, options_count, options_arguments, options_put, options_language, options_put,
    options_version, options_put, options_sign_on, options_put,
};
static void *const *const OPTIONS = OPTIONS_TABLE;

// Microsoft's loader is a static library of 11 MB whose work, for the installed runtime, is this.
static HRESULT create_environment(const wchar_t *folder, void *done) {
    typedef HRESULT(STDMETHODCALLTYPE * Create)(bool, int, PCWSTR, const void *, void *);
    static Create create;
    if (!create) {
        const wchar_t *key = L"SOFTWARE\\Microsoft\\EdgeUpdate\\ClientState\\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}";
        HKEY roots[] = { HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER };
        for (int i = 0; i < 2 && !create; i++) {
            wchar_t path[MAX_PATH] = L"", dll[MAX_PATH + 64];
            DWORD size = sizeof path;
            if (RegGetValueW(roots[i], key, L"EBWebView", RRF_RT_REG_SZ | RRF_SUBKEY_WOW6432KEY, NULL, path, &size)) continue;
#ifdef _M_ARM64
            const wchar_t *arch = L"arm64";
#else
            const wchar_t *arch = L"x64";
#endif
            _snwprintf_s(dll, _countof(dll), _TRUNCATE, L"%ls\\EBWebView\\%ls\\EmbeddedBrowserWebView.dll", path, arch);
            HMODULE module = LoadLibraryExW(dll, NULL, LOAD_WITH_ALTERED_SEARCH_PATH);
            if (module) create = (Create)(void *)GetProcAddress(module, "CreateWebViewEnvironmentWithOptionsInternal");
        }
    }
    return create ? create(true, 0, folder, &OPTIONS, done) : HRESULT_FROM_WIN32(ERROR_FILE_NOT_FOUND);
}

// ---- Windows ----

// A press on the host itself takes the keyboard back from the page before `ui` dispatches it.
static LRESULT CALLBACK host_input(HWND hwnd, UINT msg, WPARAM wp, LPARAM lp, UINT_PTR id, DWORD_PTR) {
    if ((msg == WM_LBUTTONDOWN || msg == WM_LBUTTONDBLCLK || msg == WM_POINTERDOWN) && IsChild(hwnd, GetFocus())) SetFocus(hwnd);
    if (msg == WM_NCDESTROY) RemoveWindowSubclass(hwnd, host_input, id);
    return DefSubclassProc(hwnd, msg, wp, lp);
}

static LRESULT CALLBACK popup_proc(HWND hwnd, UINT msg, WPARAM wp, LPARAM lp) {
    View *v = (View *)GetWindowLongPtrW(hwnd, GWLP_USERDATA);
    if (v && msg == WM_MOVE && v->controller) wvController_NotifyParentWindowPositionChanged(v->controller);
    if (v && msg == WM_SIZE) fill_window(v);
    if (v && msg == WM_DESTROY) {
        v->window = NULL;
        view_shut(v);
        push(v, EV_CLOSED, 0, 0, NULL, NULL);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        view_release(v);
    }
    return DefWindowProcW(hwnd, msg, wp, lp);
}

static bool popup_window(View *v, int x, int y, int w, int h) {
    static ATOM class;
    HINSTANCE instance = GetModuleHandleW(NULL);
    if (!class) {
        WNDCLASSW wc = { .lpfnWndProc = popup_proc, .hInstance = instance, .lpszClassName = L"CodeNomadWebViewPopup",
                         .hCursor = LoadCursorW(NULL, IDC_ARROW) };
        class = RegisterClassW(&wc);
    }
    HWND owner = GetAncestor(v->parent, GA_ROOTOWNER);
    v->window = CreateWindowExW(0, L"CodeNomadWebViewPopup", L"CodeNomad", WS_OVERLAPPEDWINDOW, x, y, w, h,
                                owner ? owner : v->parent, NULL, instance, NULL);
    if (!v->window) return false;
    v->refs++;
    SetWindowLongPtrW(v->window, GWLP_USERDATA, (LONG_PTR)v);
    return true;
}

// A site's popup keeps `window.opener`: the engine gives it the page once its controller exists.
static void popup_requested(View *opener, void *args) {
    if (opener->queued_popups >= 8 || !opener->env) return;
    View *v = view_new(opener, opener->origin);
    if (FAILED(wvNewWindowRequestedEventArgs_GetDeferral(args, &v->deferral))) { view_close(v); return; }
    com_retain(v->request = args);
    int x = CW_USEDEFAULT, y = CW_USEDEFAULT, w = 600, h = 800;
    void *features = NULL;
    if (SUCCEEDED(wvNewWindowRequestedEventArgs_get_WindowFeatures(args, &features))) {
        BOOL sized = FALSE, placed = FALSE;
        UINT32 a = 0, b = 0;
        wvWindowFeatures_get_HasSize(features, &sized);
        if (sized && SUCCEEDED(wvWindowFeatures_get_Width(features, &a)) && SUCCEEDED(wvWindowFeatures_get_Height(features, &b))) {
            w = (int)min(max(a, 240), 1600);
            h = (int)min(max(b, 160), 1200);
        }
        wvWindowFeatures_get_HasPosition(features, &placed);
        if (placed && SUCCEEDED(wvWindowFeatures_get_Left(features, &a)) && SUCCEEDED(wvWindowFeatures_get_Top(features, &b))) {
            x = (int)a;
            y = (int)b;
        }
        com_release(features);
    }
    if (!popup_window(v, x, y, w, h) || !create_controller(v)) { view_close(v); return; }
    opener->queued_popups++;
    push(opener, EV_POPUP, opener->on_screen ? F_OK : 0, (uint64_t)(uintptr_t)v, NULL, NULL);
}

// ---- What Blood calls ----

#undef TEXT
#define TEXT(name) const uint8_t *name, size_t name##_n
#define VIEW(raw) ((View *)(uintptr_t)(raw))

uint32_t cw_engine(void) { return 1; } // Speaks the DevTools protocol.

uint64_t cw_open(uint64_t host, uint32_t kind, uint32_t restricted, TEXT(folder), TEXT(store), TEXT(origin),
                 TEXT(scope), TEXT(prefix), TEXT(links)) {
    (void)store; (void)store_n;
    HWND parent = blood_win_hwnd_for_host(host);
    if (!IsWindow(parent)) return 0;
    (void)CoInitializeEx(NULL, COINIT_APARTMENTTHREADED);
    SetWindowSubclass(parent, host_input, 0, 0);
    char *from = text_of(origin, origin_n);
    View *v = view_new(NULL, from);
    free(from);
    v->host = host; v->parent = parent;
    v->kind = (int)kind; v->restricted = restricted != 0;
    v->popups = kind == KIND_PREVIEW && !prefix_n;
    set_text(&v->scope_origin, text_of(scope, scope_n));
    set_text(&v->prefix, text_of(prefix, prefix_n));
    if (v->popups) v->links = wide(links, links_n);
    wchar_t *path = wide(folder, folder_n);
    Handler *done = handler(v, &IID_wvCreateCoreWebView2EnvironmentCompletedHandler, on_environment);
    HRESULT hr = create_environment(path, done);
    handler_release(done);
    free(path);
    if (SUCCEEDED(hr)) return (uint64_t)(uintptr_t)v;
    view_close(v);
    return 0;
}

void cw_close(uint64_t view) { view_close(VIEW(view)); }

// The next event's sizes, or 0. `cw_take` then copies and removes it.
uint32_t cw_next(uint64_t view, EventHead *head) {
    Event *e = VIEW(view)->first;
    if (!e) return 0;
    *head = (EventHead){ e->id, e->a ? strlen(e->a) : 0, e->b ? strlen(e->b) : 0, e->kind, e->flags };
    return 1;
}

void cw_take(uint64_t view, uint8_t *a, size_t a_n, uint8_t *b, size_t b_n) {
    View *v = VIEW(view);
    Event *e = v->first;
    if (!e) return;
    if (a_n) memcpy(a, e->a, a_n);
    if (b_n) memcpy(b, e->b, b_n);
    if (e->kind == EV_POPUP) v->queued_popups--;
    if (!(v->first = e->next)) v->last = NULL;
    free(e->a); free(e->b); free(e);
}

void cw_cookie(uint64_t view, TEXT(name), TEXT(value), TEXT(domain), TEXT(path), uint32_t secure, uint32_t http_only) {
    void *web2 = com_as(VIEW(view)->web, &IID_wv_2), *jar = NULL, *cookie = NULL;
    if (web2 && SUCCEEDED(wv_2_get_CookieManager(web2, &jar))) {
        wchar_t *n = wide(name, name_n), *v = wide(value, value_n), *d = wide(domain, domain_n), *p = wide(path, path_n);
        if (SUCCEEDED(wvCookieManager_CreateCookie(jar, n, v, d, p, &cookie))) {
            wvCookie_put_IsSecure(cookie, secure != 0);
            wvCookie_put_IsHttpOnly(cookie, http_only != 0);
            wvCookieManager_AddOrUpdateCookie(jar, cookie);
        }
        free(n); free(v); free(d); free(p);
    }
    com_release(cookie); com_release(jar); com_release(web2);
}

uint32_t cw_parent(uint64_t view, uint64_t host) {
    View *v = VIEW(view);
    HWND parent = blood_win_hwnd_for_host(host);
    if (!IsWindow(parent) || !v->controller || FAILED(wvController_put_ParentWindow(v->controller, parent))) return 0;
    wvController_NotifyParentWindowPositionChanged(v->controller);
    v->parent = parent;
    v->host = host;
    SetWindowSubclass(parent, host_input, 0, 0);
    return 1;
}

uint32_t cw_bounds(uint64_t view, int32_t x, int32_t y, uint32_t w, uint32_t h, double) {
    View *v = VIEW(view);
    return v->controller && SUCCEEDED(wvController_put_Bounds(v->controller, (RECT){ x, y, x + (int)w, y + (int)h }));
}

// The engine also draws a hidden page while the agent looks at it: only `on_screen` is what a person sees.
uint32_t cw_visible(uint64_t view, uint32_t visible, uint32_t on_screen) {
    View *v = VIEW(view);
    v->on_screen = on_screen != 0;
    return v->controller && SUCCEEDED(wvController_put_IsVisible(v->controller, visible != 0));
}

uint32_t cw_zoom(uint64_t view, double zoom) {
    View *v = VIEW(view);
    return v->controller && SUCCEEDED(wvController_put_ZoomFactor(v->controller, zoom));
}

uint32_t cw_navigate(uint64_t view, TEXT(url)) {
    View *v = VIEW(view);
    if (!v->web) return 0;
    char *text = text_of(url, url_n);
    set_text(&v->origin, origin_of(text));
    free(text);
    wchar_t *target = wide(url, url_n);
    HRESULT hr = wv_Navigate(v->web, target);
    free(target);
    return SUCCEEDED(hr);
}

uint32_t cw_html(uint64_t view, TEXT(html)) {
    View *v = VIEW(view);
    if (!v->web) return 0;
    wchar_t *text = wide(html, html_n);
    v->offline_load = true;
    HRESULT hr = wv_NavigateToString(v->web, text);
    if (FAILED(hr)) v->offline_load = false;
    free(text);
    return SUCCEEDED(hr);
}

void cw_wake(uint64_t view) { blood_ui_post_event(VIEW(view)->host, 1, 0, 0, 0); }

// 0 reloads, 1 goes back, 2 goes forward.
uint32_t cw_command(uint64_t view, uint32_t command) {
    void *web = VIEW(view)->web;
    if (!web) return 0;
    return SUCCEEDED(command == 1 ? wv_GoBack(web) : command == 2 ? wv_GoForward(web) : wv_Reload(web));
}

// 0 is the page's title, 1 the engine's version. Returns the whole length.
uint64_t cw_text(uint64_t view, uint32_t what, uint8_t *out, size_t out_n) {
    View *v = VIEW(view);
    if (!v->web || !v->env) return 0;
    char *text = what ? GET(wvEnvironment_get_BrowserVersionString, v->env) : GET(wv_get_DocumentTitle, v->web);
    size_t n = strlen(text);
    memcpy(out, text, min(n, out_n));
    free(text);
    return n;
}

// The answer comes as an `EV_REPLY` with `id`; nobody waits for the answer to 0.
uint32_t cw_call(uint64_t view, uint64_t id, TEXT(session), TEXT(method), TEXT(params)) {
    View *v = VIEW(view);
    if (!v->web) return 0;
    wchar_t *s = wide(session, session_n), *m = wide(method, method_n), *p = wide(params, params_n);
    Handler *h = handler(v, &IID_wvCallDevToolsProtocolMethodCompletedHandler, on_reply);
    h->id = id;
    HRESULT hr = E_FAIL;
    if (session_n) {
        void *web11 = com_as(v->web, &IID_wv_11);
        if (web11) hr = wv_11_CallDevToolsProtocolMethodForSession(web11, s, m, p, h);
        com_release(web11);
    } else hr = wv_CallDevToolsProtocolMethod(v->web, m, p, h);
    if (FAILED(hr)) h->id = 0;
    handler_release(h);
    free(s); free(m); free(p);
    return SUCCEEDED(hr);
}

void cw_listen(uint64_t view, TEXT(method)) {
    View *v = VIEW(view);
    wchar_t *name = wide(method, method_n);
    void *receiver = NULL;
    if (v->web && SUCCEEDED(wv_GetDevToolsProtocolEventReceiver(v->web, name, &receiver))) {
        Handler *h = handler(v, &IID_wvDevToolsProtocolEventReceivedEventHandler, on_protocol);
        h->name = text_of(method, method_n);
        INT64 token;
        wvDevToolsProtocolEventReceiver_add_DevToolsProtocolEventReceived(receiver, h, &token);
        handler_release(h);
        com_release(receiver);
    }
    free(name);
}

// A window the agent opens beside the preview, without `window.opener`.
uint64_t cw_popup(uint64_t view, TEXT(origin), uint32_t focus) {
    View *opener = VIEW(view);
    if (!opener->env || !opener->popups) return 0;
    char *from = text_of(origin, origin_n);
    View *v = view_new(opener, from);
    free(from);
    if (!popup_window(v, CW_USEDEFAULT, CW_USEDEFAULT, 960, 720)) { view_close(v); return 0; }
    ShowWindow(v->window, focus ? SW_SHOWNORMAL : SW_SHOWNOACTIVATE);
    if (!create_controller(v)) { view_close(v); return 0; }
    return (uint64_t)(uintptr_t)v;
}

// 0 shows the window behind the others' focus, 1 activates it, 2 brings it to the front.
uint32_t cw_popup_show(uint64_t view, uint32_t how) {
    HWND window = VIEW(view)->window;
    if (!window) return 0;
    ShowWindow(window, how == 0 ? SW_SHOWNOACTIVATE : how == 1 ? SW_SHOWNORMAL : IsIconic(window) ? SW_RESTORE : SW_SHOW);
    if (how == 2) SetForegroundWindow(window);
    return 1;
}

// Keeps a top-level window above `owner` and minimizes it with it.
uint32_t cw_own(uint64_t host, uint64_t owner_host) {
    HWND window = blood_win_hwnd_for_host(host), owner = blood_win_hwnd_for_host(owner_host);
    if (window == owner || !IsWindow(window) || !IsWindow(owner)) return 0;
    SetLastError(0);
    return SetWindowLongPtrW(window, GWLP_HWNDPARENT, (LONG_PTR)owner) || !GetLastError();
}

// 100 ns ticks since year 1, as `DateTime.UtcTicks`: identifies this process among reused identifiers.
uint64_t cw_process_start(void) {
    FILETIME start, a, b, c;
    if (!GetProcessTimes(GetCurrentProcess(), &start, &a, &b, &c)) return 0;
    return (((uint64_t)start.dwHighDateTime << 32) | start.dwLowDateTime) + 504911232000000000ull;
}