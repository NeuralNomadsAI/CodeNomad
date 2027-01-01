// Where a window of `ui` stands, and putting it back there.
#import <AppKit/AppKit.h>

void *blood_mac_nswindow(uint64_t host);

// out: left, bottom, width, height, zoomed. Nothing in full screen: that is no place to come back to.
uint32_t cw_place_read(uint64_t host, int32_t *out, size_t n) {
    NSWindow *w = (__bridge NSWindow *)blood_mac_nswindow(host);
    if (!w || n < 5 || (w.styleMask & NSWindowStyleMaskFullScreen)) return 0;
    NSRect r = w.frame;
    out[0] = (int32_t)r.origin.x;
    out[1] = (int32_t)r.origin.y;
    out[2] = (int32_t)r.size.width;
    out[3] = (int32_t)r.size.height;
    out[4] = w.zoomed;
    return 1;
}

// Refused when no display shows the title bar there any more: the window could not be moved back.
uint32_t cw_place(uint64_t host, int32_t x, int32_t y, int32_t width, int32_t height, uint32_t zoomed) {
    NSWindow *w = (__bridge NSWindow *)blood_mac_nswindow(host);
    NSRect bar = NSMakeRect(x + width / 4, y + height - 24, width / 2, 16);
    for (NSScreen *s in NSScreen.screens) {
        if (!w || !NSIntersectsRect(s.visibleFrame, bar)) continue;
        [w setFrame:NSMakeRect(x, y, width, height) display:YES];
        if (zoomed && !w.zoomed) [w zoom:nil];
        return 1;
    }
    return 0;
}