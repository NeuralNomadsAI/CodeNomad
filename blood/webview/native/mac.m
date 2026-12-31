// WKWebView above the `ui` window's own drawing. `ui` then draws its menus on a layer above both.
#import <AppKit/AppKit.h>
#import <WebKit/WebKit.h>
#include "host.h"

void *blood_mac_nswindow(uint64_t host);
void cw_close(uint64_t view);

static NSString *string_of(const uint8_t *s, size_t n) {
    return [[NSString alloc] initWithBytes:s length:n encoding:NSUTF8StringEncoding] ?: @"";
}

static const char *utf8(NSString *s) { return s.UTF8String ?: ""; }

@interface CWView : NSObject <WKNavigationDelegate, WKUIDelegate, WKDownloadDelegate, NSWindowDelegate> {
@public
    Queue q;
    int kind;
    bool restricted, popups, on_screen, offline_load;
    bool agent; // The agent touched the page last: its file chooser stays shut.
    char *origin, *scope_origin, *prefix;
    NSString *relay, *logical;
    WKWebView *web;
    NSWindow *window; // This view's own when it is a popup.
    void *navigation; // Compared, never used.
    int cookies;      // Still being stored: the first page waits for them.
    NSURLRequest *waiting;
    WKBackForwardListItem *kept[3];
    NSString *seen_url;
    uint32_t seen_flags;
    // Drawing out of sight.
    __weak NSView *home;
    NSPanel *panel;
    NSPoint parked;
    // The keyboard's holder before an agent's step.
    NSResponder *holder;
    NSText *editor;
    NSRange selection;
    id monitor;
    __weak NSOpenPanel *chooser;
}
@end

static WKContentWorld *automation(void) { return [WKContentWorld worldWithName:@"codenomad-browser"]; }

@implementation CWView

- (void)dealloc { free(origin); free(scope_origin); free(prefix); }

// ---- What the engine reports ----

- (uint32_t)flags { return (web.canGoBack ? FLAG_BACK : 0) | (web.canGoForward ? FLAG_FORWARD : 0); }

- (void)push:(uint32_t)event flags:(uint32_t)more {
    seen_flags = self.flags;
    push(&q, event, seen_flags | more, 0, NULL, NULL);
}

- (void)located {
    NSString *url = web.URL.absoluteString;
    if (url.length) {
        seen_url = url;
        seen_flags = self.flags;
        push(&q, EV_SOURCE, seen_flags, 0, copy_of(utf8(url)), NULL);
    } else [self push:EV_HISTORY flags:0];
}

// A page can change its address without a navigation.
- (void)observeValueForKeyPath:(NSString *)path ofObject:(id)object change:(NSDictionary *)change context:(void *)context {
    (void)object; (void)change; (void)context;
    if (q.closed) return;
    if ([path isEqualToString:@"title"]) { // It can come after the end of the load.
        [self retitle:true];
        blood_ui_post_event(q.host, 1, 0, 0, 0);
        return;
    }
    if (web.loading) return;
    NSString *url = web.URL.absoluteString;
    if (url.length && ![url isEqualToString:seen_url]) [self located];
    else if (self.flags != seen_flags) [self push:EV_HISTORY flags:0];
}

- (bool)allows:(NSString *)url {
    return *prefix ? allows(false, utf8(url), scope_origin, prefix) : allows(false, utf8(url), origin, "");
}

- (void)webView:(WKWebView *)view decidePolicyForNavigationAction:(WKNavigationAction *)action
    decisionHandler:(void (^)(WKNavigationActionPolicy))decide {
    (void)view;
    NSString *url = action.request.URL.absoluteString ?: @"";
    bool offline = kind == KIND_OFFLINE, ok = false;
    if (q.closed) {
    } else if (!action.targetFrame) {
        ok = !offline && (!url.length || [self allows:url]);
    } else if (!action.targetFrame.mainFrame) {
        ok = offline ? ![url caseInsensitiveCompare:@"about:blank"] || ![url caseInsensitiveCompare:@"about:srcdoc"]
                     : allows(false, utf8(url), origin, "") || [url.lowercaseString hasPrefix:@"data:"];
    } else if (offline) {
        ok = !action.shouldPerformDownload && offline_load && ![url caseInsensitiveCompare:@"about:blank"];
        if (ok) offline_load = false;
        else if (!action.shouldPerformDownload) push(&q, EV_BLOCKED, 0, 0, NULL, NULL);
    } else if (action.shouldPerformDownload) {
        decide(allows(true, utf8(url), origin, "") ? WKNavigationActionPolicyDownload : WKNavigationActionPolicyCancel);
        return;
    } else if ((ok = [self allows:url])) {
        char *next = origin_of(utf8(url));
        if (*next) set_text(&origin, next); else free(next);
    }
    decide(ok ? WKNavigationActionPolicyAllow : WKNavigationActionPolicyCancel);
}

- (void)webView:(WKWebView *)view decidePolicyForNavigationResponse:(WKNavigationResponse *)response
    decisionHandler:(void (^)(WKNavigationResponsePolicy))decide {
    (void)view;
    NSURLResponse *r = response.response;
    NSString *disposition = [r isKindOfClass:NSHTTPURLResponse.class] ? [(NSHTTPURLResponse *)r valueForHTTPHeaderField:@"Content-Disposition"] : nil;
    disposition = [disposition stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceCharacterSet].lowercaseString;
    if (response.canShowMIMEType && ![disposition hasPrefix:@"attachment"]) { decide(WKNavigationResponsePolicyAllow); return; }
    bool ok = !q.closed && kind != KIND_OFFLINE && allows(true, utf8(r.URL.absoluteString), origin, "");
    decide(ok ? WKNavigationResponsePolicyDownload : WKNavigationResponsePolicyCancel);
}

- (void)webView:(WKWebView *)view navigationAction:(WKNavigationAction *)action didBecomeDownload:(WKDownload *)download {
    (void)view; (void)action;
    download.delegate = self;
}

- (void)webView:(WKWebView *)view navigationResponse:(WKNavigationResponse *)response didBecomeDownload:(WKDownload *)download {
    (void)view; (void)response;
    download.delegate = self;
}

- (void)download:(WKDownload *)download decideDestinationUsingResponse:(NSURLResponse *)response
    suggestedFilename:(NSString *)name completionHandler:(void (^)(NSURL *))done {
    (void)download; (void)response;
    NSString *folder = [NSHomeDirectory() stringByAppendingPathComponent:@"Downloads"];
    bool ready = [NSFileManager.defaultManager createDirectoryAtPath:folder withIntermediateDirectories:YES attributes:nil error:nil];
    char *path = ready ? download_path(utf8(folder), utf8(name)) : NULL;
    done(path ? [NSURL fileURLWithPath:@(path)] : nil);
    free(path);
}

- (void)webView:(WKWebView *)view didStartProvisionalNavigation:(WKNavigation *)started {
    navigation = (__bridge void *)started;
    push(&q, EV_STARTING, 0, 0, copy_of(utf8(view.URL.absoluteString)), NULL);
}

- (void)webView:(WKWebView *)view didCommitNavigation:(WKNavigation *)committed {
    (void)view;
    [self retitle:false];
    if (navigation == (__bridge void *)committed) [self located];
}

- (void)webView:(WKWebView *)view didFinishNavigation:(WKNavigation *)finished {
    (void)view;
    [self retitle:true];
    if (navigation != (__bridge void *)finished) return;
    [self located];
    [self push:EV_COMPLETED flags:FLAG_OK];
}

- (void)webView:(WKWebView *)view didFailNavigation:(WKNavigation *)failed withError:(NSError *)error {
    (void)view; (void)error;
    if (navigation == (__bridge void *)failed) [self push:EV_COMPLETED flags:0];
}

- (void)webView:(WKWebView *)view didFailProvisionalNavigation:(WKNavigation *)failed withError:(NSError *)error {
    [self webView:view didFailNavigation:failed withError:error];
}

// ---- Popups ----

// A popup is named by its page, or by its site until the page has a title.
- (void)retitle:(bool)finished {
    if (!window) return;
    NSString *title = finished ? web.title : nil;
    if (!title.length) {
        uint8_t out[4200];
        const char *url = utf8(web.URL.absoluteString), *r = utf8(relay), *l = utf8(logical);
        title = string_of(out, (size_t)cn_webview_title((const uint8_t *)url, strlen(url), (const uint8_t *)r, strlen(r),
                                                        (const uint8_t *)l, strlen(l), out, sizeof out));
    }
    window.title = title;
}

- (CWView *)popup:(WKWebViewConfiguration *)configuration size:(NSSize)size origin:(const char *)from {
    CWView *v = [CWView new];
    v->q.host = q.host;
    v->kind = KIND_PREVIEW;
    v->popups = true;
    v->origin = copy_of(from); v->scope_origin = copy_of(""); v->prefix = copy_of("");
    v->relay = relay; v->logical = logical;
    v->window = [[NSWindow alloc] initWithContentRect:NSMakeRect(0, 0, size.width, size.height)
        styleMask:NSWindowStyleMaskTitled | NSWindowStyleMaskClosable | NSWindowStyleMaskResizable
        backing:NSBackingStoreBuffered defer:NO];
    v->window.releasedWhenClosed = NO;
    v->window.delegate = v;
    [v->window center];
    [v start:configuration frame:NSMakeRect(0, 0, size.width, size.height)];
    return v;
}

- (WKWebView *)webView:(WKWebView *)view createWebViewWithConfiguration:(WKWebViewConfiguration *)configuration
    forNavigationAction:(WKNavigationAction *)action windowFeatures:(WKWindowFeatures *)features {
    NSString *url = action.request.URL.absoluteString ?: @""; // Empty for `window.open("")`.
    if (q.closed || kind == KIND_OFFLINE || (url.length && ![self allows:url])) return nil;
    if (!popups) {
        if (url.length) [view loadRequest:[NSURLRequest requestWithURL:action.request.URL]];
        return nil;
    }
    if (q.popups >= MAX_POPUPS) return nil;
    NSSize size = NSMakeSize(features.width ? fmin(fmax(features.width.doubleValue, 240), 1600) : 600,
                             features.height ? fmin(fmax(features.height.doubleValue, 160), 1200) : 800);
    // `window.opener` needs a fresh view with this very configuration.
    CWView *v = [self popup:configuration size:size origin:origin];
    push(&q, EV_POPUP, on_screen ? FLAG_OK : 0, (uint64_t)CFBridgingRetain(v), NULL, NULL);
    return v->web;
}

- (void)webViewDidClose:(WKWebView *)view { (void)view; [window close]; }

- (void)windowWillClose:(NSNotification *)notification {
    (void)notification;
    [chooser cancel:nil];
    window.contentView = nil;
    push(&q, EV_CLOSED, 0, 0, NULL, NULL);
}

// ---- File chooser ----

- (void)webView:(WKWebView *)view runOpenPanelWithParameters:(WKOpenPanelParameters *)parameters
    initiatedByFrame:(WKFrameInfo *)frame completionHandler:(void (^)(NSArray<NSURL *> *))done {
    (void)frame;
    // A site can ask well after its click handler returned: the agent's click counts until the person's next one.
    if (q.closed || kind == KIND_OFFLINE || agent) { done(nil); return; }
    [chooser cancel:nil];
    NSOpenPanel *open = [NSOpenPanel openPanel];
    open.canChooseFiles = YES;
    open.canChooseDirectories = parameters.allowsDirectories;
    open.allowsMultipleSelection = parameters.allowsMultipleSelection;
    chooser = open;
    void (^chosen)(NSModalResponse) = ^(NSModalResponse response) { done(response == NSModalResponseOK ? open.URLs : nil); };
    NSWindow *host = view.window;
    if (host.visible && host.alphaValue > 0) [open beginSheetModalForWindow:host completionHandler:chosen];
    else [open beginWithCompletionHandler:chosen];
}

// The agent's steps go straight to the view: what this sees comes from the person.
- (void)watch {
    __weak CWView *weak = self;
    NSEventMask mask = NSEventMaskLeftMouseDown | NSEventMaskRightMouseDown | NSEventMaskOtherMouseDown | NSEventMaskKeyDown;
    monitor = [NSEvent addLocalMonitorForEventsMatchingMask:mask handler:^NSEvent *(NSEvent *event) {
        CWView *v = weak;
        if (v && v->agent && [v aimed:event]) v->agent = false;
        return event;
    }];
}

- (bool)holds:(NSResponder *)responder {
    return [responder isKindOfClass:NSView.class] && [(NSView *)responder isDescendantOf:web];
}

- (bool)aimed:(NSEvent *)event {
    if (!web.window || event.window != web.window) return false;
    if (event.type == NSEventTypeKeyDown) return [self holds:web.window.firstResponder];
    return !web.hiddenOrHasHiddenAncestor && [web mouse:[web convertPoint:event.locationInWindow fromView:nil] inRect:web.bounds];
}

// ---- Placement ----

- (void)start:(WKWebViewConfiguration *)configuration frame:(NSRect)frame {
    web = [[WKWebView alloc] initWithFrame:frame configuration:configuration];
    web.hidden = YES;
    web.allowsBackForwardNavigationGestures = NO;
    web.navigationDelegate = self;
    web.UIDelegate = self;
    for (NSString *key in @[@"URL", @"title", @"canGoBack", @"canGoForward"]) [web addObserver:self forKeyPath:key options:0 context:NULL];
    if (kind == KIND_PREVIEW) [self watch];
    push(&q, EV_CREATED, FLAG_OK, 0, NULL, NULL);
}

// Even a hidden view can take the window's keyboard when its page focuses a field: it leaves the window.
- (void)park {
    if (!web.hidden || window || !web.superview) return;
    home = web.superview;
    [web removeFromSuperview];
}

- (void)attach {
    [self stopDrawing];
    if (home) [home addSubview:web positioned:NSWindowAbove relativeTo:nil];
    home = nil;
}

// WebKit runs frames only in a window nothing covers: a transparent panel of one point, with the page beside it.
- (void)draw {
    if (panel || !web.hidden || q.closed || kind != KIND_PREVIEW) return;
    panel = [[NSPanel alloc] initWithContentRect:NSMakeRect(0, 0, 1, 1) styleMask:NSWindowStyleMaskNonactivatingPanel
        backing:NSBackingStoreBuffered defer:NO];
    panel.releasedWhenClosed = NO;
    panel.alphaValue = 0;
    panel.animationBehavior = NSWindowAnimationBehaviorNone;
    panel.accessibilityElement = NO;
    panel.accessibilityChildren = @[]; // Or the hidden page is listed among the person's windows.
    panel.opaque = NO;
    panel.hasShadow = NO;
    panel.ignoresMouseEvents = YES;
    panel.level = NSFloatingWindowLevel + 1; // A palette moving to the front must not cover it.
    panel.hidesOnDeactivate = NO;
    panel.excludedFromWindowsMenu = YES;
    panel.collectionBehavior = NSWindowCollectionBehaviorTransient | NSWindowCollectionBehaviorIgnoresCycle |
                               NSWindowCollectionBehaviorFullScreenAuxiliary;
    [panel center];
    // Before the page is in it, or AppKit focuses the page's first field.
    [panel orderFrontRegardless];
    [self park];
    parked = web.frame.origin;
    [web setFrameOrigin:NSMakePoint(-web.frame.size.width - 1, 0)];
    [panel.contentView addSubview:web];
    web.hidden = NO;
}

- (void)stopDrawing {
    if (!panel) return;
    web.hidden = YES;
    [web removeFromSuperview];
    [web setFrameOrigin:parked];
    [panel close];
    panel = nil;
}

// ---- The agent's steps ----

// WebKit can ask for the focus at any moment of a gesture. Only a move from another control to this page is undone.
- (void)keepKeyboard {
    if (panel) return;
    [self park];
    NSResponder *first = web.window.firstResponder;
    if (holder || !first || [self holds:first]) return;
    holder = first;
    // AppKit shares one editor among its text fields: the field itself comes back first.
    NSText *text = [first isKindOfClass:NSText.class] ? (NSText *)first : nil;
    if (text.fieldEditor && [text.delegate isKindOfClass:NSResponder.class]) {
        editor = text;
        selection = text.selectedRange;
        holder = (NSResponder *)text.delegate;
    }
}

- (void)returnKeyboard {
    NSResponder *back = holder;
    NSText *text = editor;
    holder = nil; editor = nil;
    NSWindow *host = web.window;
    if (!back || !host || ![self holds:host.firstResponder]) return;
    if ([back isKindOfClass:NSView.class] && ((NSView *)back).window != host) return;
    if ([host makeFirstResponder:back] && text && host.firstResponder == text && NSMaxRange(selection) <= text.string.length)
        text.selectedRange = selection;
}

- (bool)send:(uint32_t)action x:(double)x y:(double)y dx:(double)dx dy:(double)dy {
    enum { MOVE, DRAG, DOWN, UP, WHEEL };
    double zoom = web.pageZoom;
    NSPoint point = [web convertPoint:NSMakePoint(x * zoom, y * zoom) toView:nil];
    if (action == WHEEL) {
        CGEventRef wheel = CGEventCreateScrollWheelEvent2(NULL, kCGScrollEventUnitPixel, 2, (int32_t)lround(-dy * zoom), (int32_t)lround(-dx * zoom), 0);
        if (!wheel) return false;
        // Without a window, WebKit reads this location as if it were the window's: only the axis turns.
        CGEventSetLocation(wheel, CGPointMake(point.x, CGDisplayBounds(CGMainDisplayID()).size.height - point.y));
        NSEvent *event = [NSEvent eventWithCGEvent:wheel];
        CFRelease(wheel);
        if (event) [web scrollWheel:event];
        return event != nil;
    }
    // A move only reaches the front window's tracking area; a drag without a button reaches any view.
    NSEventType type = action == DOWN ? NSEventTypeLeftMouseDown : action == UP ? NSEventTypeLeftMouseUp : NSEventTypeLeftMouseDragged;
    NSEvent *event = [NSEvent mouseEventWithType:type location:point modifierFlags:0 timestamp:NSProcessInfo.processInfo.systemUptime
        windowNumber:web.window.windowNumber context:nil eventNumber:0 clickCount:action != MOVE
        pressure:action == DOWN || action == DRAG ? 1 : 0];
    if (!event) return false;
    if (action == DOWN) [web mouseDown:event];
    else if (action == UP) [web mouseUp:event];
    else [web mouseDragged:event];
    return true;
}

- (void)snapshot:(uint64_t)call {
    [web takeSnapshotWithConfiguration:nil completionHandler:^(NSImage *image, NSError *error) {
        // Not every image WebKit returns can be encoded directly.
        NSData *tiff = error ? nil : image.TIFFRepresentation;
        NSBitmapImageRep *bitmap = tiff ? [NSBitmapImageRep imageRepWithData:tiff] : nil;
        NSString *png = [[bitmap representationUsingType:NSBitmapImageFileTypePNG properties:@{}] base64EncodedStringWithOptions:0];
        push(&self->q, EV_REPLY, png ? FLAG_OK : 0, call, png ? copy_of(utf8([NSString stringWithFormat:@"{\"data\":\"%@\"}", png])) : NULL, NULL);
    }];
}

- (void)close {
    queue_close(&q, cw_close);
    [self stopDrawing];
    [chooser cancel:nil];
    if (monitor) [NSEvent removeMonitor:monitor];
    for (NSString *key in @[@"URL", @"title", @"canGoBack", @"canGoForward"]) [web removeObserver:self forKeyPath:key];
    web.navigationDelegate = nil;
    web.UIDelegate = nil;
    [web stopLoading];
    web.hidden = YES;
    window.delegate = nil;
    window.contentView = nil;
    [window close];
    [web removeFromSuperview];
    monitor = nil; web = nil; window = nil; waiting = nil; holder = nil; editor = nil;
}

@end

// ---- What Blood calls ----

static CWView *view_of(uint64_t view) { return (__bridge CWView *)(void *)view; }

static WKWebViewConfiguration *configuration_of(WKWebsiteDataStore *store, NSString *links, NSString *history) {
    WKWebViewConfiguration *c = [WKWebViewConfiguration new];
    c.websiteDataStore = store;
    c.preferences.javaScriptCanOpenWindowsAutomatically = NO;
    if (links) [c.userContentController addUserScript:[[WKUserScript alloc] initWithSource:links
        injectionTime:WKUserScriptInjectionTimeAtDocumentStart forMainFrameOnly:YES]];
    // Registering it also keeps its world alive between programs.
    if (history) [c.userContentController addUserScript:[[WKUserScript alloc] initWithSource:history
        injectionTime:WKUserScriptInjectionTimeAtDocumentStart forMainFrameOnly:NO inContentWorld:automation()]];
    return c;
}

static WKWebsiteDataStore *store_of(uint32_t kind, const uint8_t *id, size_t n) {
    if (kind == KIND_OFFLINE) return WKWebsiteDataStore.nonPersistentDataStore;
    if (@available(macOS 14, *)) if (n == 16) return [WKWebsiteDataStore dataStoreForIdentifier:[[NSUUID alloc] initWithUUIDBytes:id]];
    // Without stores of their own, SideCars stay apart from the previews.
    return kind == KIND_PREVIEW ? WKWebsiteDataStore.defaultDataStore : WKWebsiteDataStore.nonPersistentDataStore;
}

uint32_t cw_engine(void) { return 2; }

uint64_t cw_open(uint64_t host, uint32_t kind, uint32_t restricted, TEXT_ARG(folder), TEXT_ARG(store), TEXT_ARG(origin),
                 TEXT_ARG(scope), TEXT_ARG(prefix), TEXT_ARG(links), TEXT_ARG(history)) {
    (void)folder; (void)folder_n;
    NSView *parent = ((__bridge NSWindow *)blood_mac_nswindow(host)).contentView;
    if (!parent) return 0;
    CWView *v = [CWView new];
    v->q.host = host;
    v->kind = (int)kind;
    v->restricted = restricted != 0;
    v->popups = kind == KIND_PREVIEW && !prefix_n;
    v->origin = text_of(origin, origin_n);
    v->scope_origin = text_of(scope, scope_n);
    v->prefix = text_of(prefix, prefix_n);
    WKWebViewConfiguration *c = configuration_of(store_of(kind, store, store_n), v->popups ? string_of(links, links_n) : nil,
                                                 kind == KIND_PREVIEW ? string_of(history, history_n) : nil);
    c.preferences.javaScriptCanOpenWindowsAutomatically = !restricted && kind == KIND_SIDECAR;
    [v start:c frame:NSMakeRect(0, 0, 1, 1)];
    if (kind == KIND_OFFLINE && restricted) v->web.allowsLinkPreview = NO;
    [parent addSubview:v->web positioned:NSWindowAbove relativeTo:nil];
    return (uint64_t)CFBridgingRetain(v);
}

void cw_close(uint64_t view) {
    CWView *v = CFBridgingRelease((void *)view);
    [v close];
}

uint32_t cw_next(uint64_t view, EventHead *head) { return queue_head(&view_of(view)->q, head); }

void cw_take(uint64_t view, uint8_t *a, size_t a_n, uint8_t *b, size_t b_n) { queue_take(&view_of(view)->q, a, a_n, b, b_n); }

void cw_wake(uint64_t view) { blood_ui_post_event(view_of(view)->q.host, 1, 0, 0, 0); }

void cw_cookie(uint64_t view, TEXT_ARG(name), TEXT_ARG(value), TEXT_ARG(domain), TEXT_ARG(path), uint32_t secure, uint32_t http_only) {
    CWView *v = view_of(view);
    NSMutableDictionary *p = [@{ NSHTTPCookieName: string_of(name, name_n), NSHTTPCookieValue: string_of(value, value_n),
                                 NSHTTPCookieDomain: string_of(domain, domain_n), NSHTTPCookiePath: string_of(path, path_n) } mutableCopy];
    if (secure) p[NSHTTPCookieSecure] = @"TRUE";
    if (http_only) p[@"HttpOnly"] = @"TRUE";
    NSHTTPCookie *cookie = [NSHTTPCookie cookieWithProperties:p];
    if (!cookie) return;
    v->cookies++;
    [v->web.configuration.websiteDataStore.httpCookieStore setCookie:cookie completionHandler:^{
        if (--v->cookies || !v->waiting) return;
        [v->web loadRequest:v->waiting];
        v->waiting = nil;
    }];
}

uint32_t cw_parent(uint64_t view, uint64_t host) {
    CWView *v = view_of(view);
    NSView *parent = ((__bridge NSWindow *)blood_mac_nswindow(host)).contentView;
    if (!parent || !v->web) return 0;
    [v attach];
    [parent addSubview:v->web positioned:NSWindowAbove relativeTo:nil];
    v->q.host = host;
    return 1;
}

uint32_t cw_bounds(uint64_t view, int32_t x, int32_t y, uint32_t w, uint32_t h, double scale) {
    CWView *v = view_of(view);
    [v stopDrawing];
    NSView *parent = v->web.superview ?: v->home;
    if (!parent) return 0;
    double height = fmax(h / scale, 1), top = y / scale;
    v->web.frame = NSMakeRect(x / scale, parent.flipped ? top : parent.frame.size.height - top - height, fmax(w / scale, 1), height);
    return 1;
}

uint32_t cw_visible(uint64_t view, uint32_t visible, uint32_t on_screen) {
    CWView *v = view_of(view);
    if (!v->web) return 0;
    v->on_screen = on_screen != 0;
    if (visible) {
        [v attach];
        if (v->window && v->window.contentView != v->web) v->window.contentView = v->web;
    }
    if (visible || !v->panel) v->web.hidden = !visible;
    return 1;
}

void cw_hidden(uint64_t view, uint32_t draw) {
    if (draw) [view_of(view) draw]; else [view_of(view) stopDrawing];
}

uint32_t cw_zoom(uint64_t view, double zoom) { view_of(view)->web.pageZoom = zoom; return 1; }

void cw_identity(uint64_t view, TEXT_ARG(agent), uint32_t reload) {
    WKWebView *web = view_of(view)->web;
    web.customUserAgent = agent_n ? string_of(agent, agent_n) : nil;
    if (reload) [web reload];
}

uint32_t cw_navigate(uint64_t view, TEXT_ARG(url)) {
    CWView *v = view_of(view);
    NSURL *target = [NSURL URLWithString:string_of(url, url_n)];
    if (!v->web || !target) return 0;
    set_text(&v->origin, origin_of(utf8(target.absoluteString)));
    NSURLRequest *request = [NSURLRequest requestWithURL:target];
    if (v->cookies) v->waiting = request; else [v->web loadRequest:request];
    return 1;
}

uint32_t cw_html(uint64_t view, TEXT_ARG(html)) {
    CWView *v = view_of(view);
    v->offline_load = true;
    return [v->web loadHTMLString:string_of(html, html_n) baseURL:nil] != nil;
}

uint32_t cw_command(uint64_t view, uint32_t command) {
    WKWebView *web = view_of(view)->web;
    if (command == 1) [web goBack]; else if (command == 2) [web goForward]; else [web reload];
    return web != nil;
}

// 0 is the page's title, 2 the current history item's address.
uint64_t cw_text(uint64_t view, uint32_t what, uint8_t *out, size_t out_n) {
    WKWebView *web = view_of(view)->web;
    const char *text = utf8(what == 0 ? web.title : what == 2 ? web.backForwardList.currentItem.URL.absoluteString : nil);
    size_t n = strlen(text);
    memcpy(out, text, MIN(n, out_n));
    return n;
}

// World 0 is the automation's, 1 the comments'. The program returns a string.
uint32_t cw_script(uint64_t view, uint64_t call, uint32_t world, TEXT_ARG(source)) {
    CWView *v = view_of(view);
    if (!v->web) return 0;
    bool kept = v->holder != nil;
    [v->web evaluateJavaScript:string_of(source, source_n) inFrame:nil inContentWorld:world ? WKContentWorld.defaultClientWorld : automation()
             completionHandler:^(id value, NSError *error) {
        if (kept) [v returnKeyboard];
        NSString *text = !error && [value isKindOfClass:NSString.class] ? value : nil;
        if (call) push(&v->q, EV_REPLY, text ? FLAG_OK : 0, call, text ? copy_of(utf8(text)) : NULL, NULL);
    }];
    return 1;
}

// `action` is an `INPUT_*` of `webkit.blood`. The program that follows gives the keyboard back.
uint32_t cw_input(uint64_t view, uint32_t action, double x, double y, double dx, double dy) {
    enum { DOWN = 2, CLICK = 5 };
    CWView *v = view_of(view);
    if (!v->web) return 0;
    [v keepKeyboard];
    bool before = v->agent;
    if (action == DOWN || action == CLICK) v->agent = true;
    if (action >= CLICK || [v send:action x:x y:y dx:dx dy:dy]) return 1;
    v->agent = before;
    return 0;
}

uint32_t cw_capture(uint64_t view, uint64_t call) {
    CWView *v = view_of(view);
    if (!v->web) return 0;
    NSPanel *panel = v->panel;
    if (!panel) { [v snapshot:call]; return 1; }
    // WebKit can answer before the first frame. The timer covers a system that suspends its frames.
    [v->web callAsyncJavaScript:@"return new Promise(done => {"
        "const id = requestAnimationFrame(() => { clearTimeout(timer); done() });"
        "const timer = setTimeout(() => { cancelAnimationFrame(id); done() }, 500) })"
        arguments:nil inFrame:nil inContentWorld:WKContentWorld.defaultClientWorld completionHandler:^(id value, NSError *error) {
        (void)value; (void)error;
        if (v->web && v->panel == panel) [v snapshot:call]; else push(&v->q, EV_REPLY, 0, call, NULL, NULL);
    }];
    return 1;
}

void cw_history(uint64_t view, uint32_t keep, uint64_t *items, size_t n) {
    CWView *v = view_of(view);
    WKBackForwardList *list = v->web.backForwardList;
    for (size_t i = 0; i < n && i < 3; i++) {
        WKBackForwardListItem *item = [list itemAtIndex:(NSInteger)i - 1];
        items[i] = (uint64_t)(__bridge void *)item;
        if (keep) v->kept[i] = item;
    }
}

uint32_t cw_traverse(uint64_t view, uint32_t forward) {
    WKWebView *web = view_of(view)->web;
    WKBackForwardListItem *item = [web.backForwardList itemAtIndex:forward ? 1 : -1];
    if (item) [web goToBackForwardListItem:item];
    return item != nil;
}

uint64_t cw_popup(uint64_t view, TEXT_ARG(origin), uint32_t focus) {
    CWView *opener = view_of(view);
    if (!opener->web || !opener->popups) return 0;
    NSArray<WKUserScript *> *scripts = opener->web.configuration.userContentController.userScripts;
    WKWebViewConfiguration *c = configuration_of(opener->web.configuration.websiteDataStore, nil, nil);
    for (WKUserScript *script in scripts) [c.userContentController addUserScript:script];
    char *from = text_of(origin, origin_n);
    CWView *v = [opener popup:c size:NSMakeSize(960, 720) origin:from];
    free(from);
    uint64_t raw = (uint64_t)CFBridgingRetain(v);
    cw_visible(raw, 1, 1);
    if (focus) [v->window makeKeyAndOrderFront:nil]; else [v->window orderFront:nil];
    return raw;
}

uint32_t cw_popup_show(uint64_t view, uint32_t how) {
    NSWindow *window = view_of(view)->window;
    if (!window) return 0;
    if (how == 2) [window deminiaturize:nil];
    if (how) [window makeKeyAndOrderFront:nil]; else [window orderFront:nil];
    return 1;
}

void cw_names(uint64_t view, TEXT_ARG(relay), TEXT_ARG(logical)) {
    CWView *v = view_of(view);
    v->relay = string_of(relay, relay_n);
    v->logical = string_of(logical, logical_n);
}

// Only the DevTools engine and Windows have these.
uint32_t cw_call(uint64_t view, uint64_t id, TEXT_ARG(session), TEXT_ARG(method), TEXT_ARG(params)) {
    (void)view; (void)id; (void)session; (void)session_n; (void)method; (void)method_n; (void)params; (void)params_n;
    return 0;
}
void cw_listen(uint64_t view, TEXT_ARG(method)) { (void)view; (void)method; (void)method_n; }
uint32_t cw_own(uint64_t host, uint64_t owner) { (void)host; (void)owner; return 0; }
uint64_t cw_process_start(void) { return 0; }
