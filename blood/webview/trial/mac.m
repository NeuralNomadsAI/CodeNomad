// Runs `mac.m` alone in a real window, since Blood has no Intel Mac build: `ui`'s and Blood's functions are
// stood in for. clang -fobjc-arc -framework AppKit -framework WebKit -o mac ../native/mac.m mac.m && ./mac http://localhost:PORT
#import <AppKit/AppKit.h>
#import <WebKit/WebKit.h>
#include "../native/host.h"

static NSWindow *windows[3];
static int woken;
void *blood_mac_nswindow(uint64_t host) { return (__bridge void *)windows[host]; }
uint64_t blood_ui_post_event(uint64_t h, uint64_t k, uint64_t m, int64_t a, int64_t b) { (void)h; (void)k; (void)m; (void)a; (void)b; woken++; return 0; }
uint32_t cn_webview_allows(uint32_t download, const uint8_t *url, size_t n, const uint8_t *o, size_t on, const uint8_t *p, size_t pn) {
    (void)download; (void)o; (void)on; (void)p; (void)pn;
    return (n >= 4 && !memcmp(url, "http", 4)) || (n == 11 && !memcmp(url, "about:blank", 11));
}
static uint64_t give(uint8_t *out, const char *s) { memcpy(out, s, strlen(s)); return strlen(s); }
uint64_t cn_webview_origin(const uint8_t *u, size_t n, uint8_t *out, size_t c) { (void)u; (void)n; (void)c; return give(out, "http://localhost"); }
uint64_t cn_webview_title(const uint8_t *u, size_t n, const uint8_t *r, size_t rn, const uint8_t *l, size_t ln, uint8_t *out, size_t c) {
    (void)u; (void)n; (void)r; (void)rn; (void)l; (void)ln; (void)c;
    return give(out, "popup");
}
uint64_t cn_webview_download(const uint8_t *s, size_t n, uint64_t i, uint8_t *out, size_t c) { (void)s; (void)n; (void)i; (void)c; return give(out, "f"); }

uint64_t cw_open(uint64_t, uint32_t, uint32_t, const uint8_t *, size_t, const uint8_t *, size_t, const uint8_t *, size_t, const uint8_t *, size_t,
                 const uint8_t *, size_t, const uint8_t *, size_t, const uint8_t *, size_t);
void cw_close(uint64_t);
uint64_t cw_text(uint64_t, uint32_t, uint8_t *, size_t);
uint32_t cw_next(uint64_t, EventHead *);
void cw_take(uint64_t, uint8_t *, size_t, uint8_t *, size_t);
uint32_t cw_bounds(uint64_t, int32_t, int32_t, uint32_t, uint32_t, double);
uint32_t cw_visible(uint64_t, uint32_t, uint32_t);
void cw_hidden(uint64_t, uint32_t);
uint32_t cw_navigate(uint64_t, const uint8_t *, size_t);
uint32_t cw_html(uint64_t, const uint8_t *, size_t);
uint32_t cw_script(uint64_t, uint64_t, uint32_t, const uint8_t *, size_t);
uint32_t cw_input(uint64_t, uint32_t, double, double, double, double);
uint32_t cw_capture(uint64_t, uint64_t);
void cw_history(uint64_t, uint32_t, uint64_t *, size_t);
uint32_t cw_traverse(uint64_t, uint32_t);
void cw_identity(uint64_t, const uint8_t *, size_t, uint32_t);
uint32_t cw_parent(uint64_t, uint64_t);
void cw_cookie(uint64_t, const uint8_t *, size_t, const uint8_t *, size_t, const uint8_t *, size_t, const uint8_t *, size_t, uint32_t, uint32_t);
uint64_t cw_popup(uint64_t, const uint8_t *, size_t, uint32_t);
uint32_t cw_popup_show(uint64_t, uint32_t);

#define S(s) (const uint8_t *)(s), strlen(s)

static NSMutableDictionary<NSNumber *, NSNumber *> *seen; // How many of each kind, for the view last pumped.
static NSString *answer;
static uint64_t popup;
static uint32_t flags;

static void pump(uint64_t view, double seconds, bool (^until)(void)) {
    NSDate *end = [NSDate dateWithTimeIntervalSinceNow:seconds];
    while (end.timeIntervalSinceNow > 0 && !(until && until())) {
        NSEvent *e = [NSApp nextEventMatchingMask:NSEventMaskAny untilDate:[NSDate dateWithTimeIntervalSinceNow:0.01] inMode:NSDefaultRunLoopMode dequeue:YES];
        if (e) [NSApp sendEvent:e];
        for (EventHead h; cw_next(view, &h);) {
            char *a = calloc(h.a_len + 1, 1), *b = calloc(h.b_len + 1, 1);
            cw_take(view, (uint8_t *)a, h.a_len, (uint8_t *)b, h.b_len);
            seen[@(h.kind)] = @(seen[@(h.kind)].intValue + 1);
            if (h.kind == EV_REPLY) answer = h.flags & FLAG_OK ? @(a) : @"refused";
            if (h.kind == EV_POPUP) popup = h.id;
            if (h.kind == EV_COMPLETED) flags = h.flags;
            free(a); free(b);
        }
    }
}

static bool wait_for(uint64_t view, int kind) {
    [seen removeAllObjects];
    pump(view, 8, ^bool { return seen[@(kind)] != nil; });
    return seen[@(kind)] != nil;
}

// `expression` as the page sees it, through the DOM the worlds share.
static NSString *js(uint64_t view, const char *expression) {
    answer = nil;
    char source[4096];
    snprintf(source, sizeof source, "String(%s)", expression);
    cw_script(view, 1, 0, S(source));
    pump(view, 5, ^bool { return answer != nil; });
    return answer;
}

static bool becomes(uint64_t view, const char *expression, NSString *want) {
    for (int i = 0; i < 60; i++) {
        if ([js(view, expression) isEqualToString:want]) return true;
        pump(view, 0.05, nil);
    }
    return false;
}

static int failures;
static void check(const char *name, bool ok) {
    printf("%s %s%s%s\n", ok ? "ok  " : "FAIL", name, ok ? "" : ": ", ok ? "" : (answer.length > 200 ? [answer substringToIndex:200] : answer).UTF8String ?: "");
    failures += !ok;
}

static void click(uint64_t view, double x, double y) {
    for (uint32_t action = 2; action <= 3; action++) { cw_input(view, action, x, y, 0, 0); js(view, "1"); }
}

static uint64_t open_view(uint32_t kind, const char *site) {
    uint8_t store[16] = { 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16 };
    return cw_open(1, kind, kind == KIND_OFFLINE, S(""), store, 16, S(site), S(""), S(""), S("window.linked = 1"), S("1"));
}

int main(int argc, char **argv) {
    @autoreleasepool {
        const char *site = argc > 1 ? argv[1] : "http://localhost:8000";
        [NSApplication sharedApplication];
        NSApp.activationPolicy = NSApplicationActivationPolicyRegular;
        [NSApp finishLaunching];
        seen = [NSMutableDictionary new];
        for (int i = 1; i <= 2; i++) {
            windows[i] = [[NSWindow alloc] initWithContentRect:NSMakeRect(100 * i, 200, 700, 500) styleMask:NSWindowStyleMaskTitled backing:NSBackingStoreBuffered defer:NO];
            windows[i].releasedWhenClosed = NO;
            [windows[i] orderFront:nil];
        }
        NSTextField *field = [[NSTextField alloc] initWithFrame:NSMakeRect(400, 450, 200, 24)];
        [windows[1].contentView addSubview:field];
        [windows[1] makeKeyAndOrderFront:nil];
        [windows[1] makeFirstResponder:field];

        uint64_t view = open_view(KIND_PREVIEW, site);
        check("create", view && wait_for(view, EV_CREATED));
        cw_bounds(view, 0, 100, 700, 400, 1);
        cw_visible(view, 1, 1);
        char url[256];
        snprintf(url, sizeof url, "%s/", site);
        cw_navigate(view, S(url));
        check("load", wait_for(view, EV_COMPLETED) && flags & FLAG_OK);
        check("bounds", becomes(view, "innerWidth + 'x' + innerHeight", @"700x400"));
        click(view, 60, 35);
        check("pointer", becomes(view, "count.dataset.clicks", @"1"));
        click(view, 60, 75);
        check("the page took no keyboard", becomes(view, "document.activeElement.id", @"text") && windows[1].firstResponder == field.currentEditor);
        cw_input(view, 4, 60, 300, 0, 120);
        check("wheel", becomes(view, "scrollY > 0", @"true"));
        js(view, "scrollTo(0, 0)");
        answer = nil;
        cw_capture(view, 2);
        pump(view, 5, ^bool { return answer != nil; });
        check("capture", [answer hasPrefix:@"{\"data\":\"iVBOR"]);

        cw_visible(view, 0, 0);
        pump(view, 0.3, nil);
        NSString *still = js(view, "document.body.dataset.frames");
        pump(view, 0.3, nil);
        check("hidden page is still", [js(view, "document.body.dataset.frames") isEqualToString:still]);
        cw_hidden(view, 1);
        pump(view, 0.6, nil);
        check("hidden page draws on request", ![js(view, "document.body.dataset.frames") isEqualToString:still]);
        answer = nil;
        cw_capture(view, 3);
        pump(view, 5, ^bool { return answer != nil; });
        check("capture out of sight", [answer hasPrefix:@"{\"data\":\"iVBOR"]);
        click(view, 60, 35);
        check("pointer out of sight", becomes(view, "count.dataset.clicks", @"2"));
        cw_hidden(view, 0);
        cw_visible(view, 1, 1);
        check("shown again", becomes(view, "innerWidth", @"700") && windows[1].firstResponder == field.currentEditor);

        popup = 0;
        click(view, 60, 155);
        pump(view, 5, ^bool { return popup != 0; });
        check("a site's popup", popup != 0);
        if (popup) {
            uint64_t child = popup;
            check("popup loads", wait_for(child, EV_COMPLETED));
            cw_popup_show(child, 0);
            check("popup has its opener", becomes(view, "document.body.dataset.said", @"opened true"));
            js(child, "document.title = 'closing', setTimeout(() => document.querySelector('script').after(Object.assign(document.createElement('script'), { textContent: 'close()' })), 50)");
            check("popup closes itself", wait_for(child, EV_CLOSED));
            cw_close(child);
        }
        uint64_t second = cw_popup(view, S(site), 0);
        cw_navigate(second, S(url));
        check("the agent's popup", wait_for(second, EV_COMPLETED) && flags & FLAG_OK);
        cw_close(second);

        cw_identity(view, S("Phone"), 1);
        check("phone", wait_for(view, EV_COMPLETED) && becomes(view, "navigator.userAgent", @"Phone"));
        uint64_t items[3] = { 0 };
        snprintf(url, sizeof url, "%s/second", site);
        cw_navigate(view, S(url));
        check("navigate", wait_for(view, EV_COMPLETED));
        cw_history(view, 1, items, 3);
        check("history", items[0] && items[1] && !items[2]);
        check("back", cw_traverse(view, 0) && becomes(view, "location.pathname", @"/"));
        [seen removeAllObjects];
        js(view, "history.pushState(1, '', '#pushed')");
        pump(view, 2, ^bool { return seen[@(EV_SOURCE)] != nil; });
        check("an address the page changes", seen[@(EV_SOURCE)] != nil);
        int before = woken;
        js(view, "void (document.title = 'Later')");
        pump(view, 1, ^bool { return woken > before + 1; });
        uint8_t title[64] = { 0 };
        cw_text(view, 0, title, sizeof title - 1);
        check("a later title wakes the window", woken > before + 1 && !strcmp((char *)title, "Later"));
        check("another window", cw_parent(view, 2) && cw_bounds(view, 0, 0, 300, 200, 1) && becomes(view, "innerWidth", @"300"));
        cw_close(view);

        uint64_t car = open_view(KIND_SIDECAR, site);
        cw_cookie(car, S("s"), S("seeded"), S("localhost"), S("/"), 0, 1);
        snprintf(url, sizeof url, "%s/cookie", site);
        cw_navigate(car, S(url));
        check("SideCar and its cookie", wait_for(car, EV_COMPLETED) && becomes(car, "document.title.includes('s=seeded')", @"true"));
        cw_close(car);
        uint64_t document = open_view(KIND_OFFLINE, "");
        cw_html(document, S("<title>Document</title><script>setTimeout(() => location = 'http://localhost/', 100)</script>"));
        check("offline document stays", wait_for(document, EV_BLOCKED) && becomes(document, "document.title", @"Document"));
        cw_close(document);
        printf("%d failed\n", failures);
        return failures != 0;
    }
}