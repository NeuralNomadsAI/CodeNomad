// Where a window of `ui` stands, and putting it back there.
#include <windows.h>
#include <stddef.h>
#include <stdint.h>

void *blood_win_hwnd_for_host(uint64_t host);

// out: left, top, width, height, maximized, in the coordinates SetWindowPlacement takes back.
uint32_t cw_place_read(uint64_t host, int32_t *out, size_t n) {
    HWND w = blood_win_hwnd_for_host(host);
    WINDOWPLACEMENT p = {.length = sizeof p};
    if (!w || n < 5 || !GetWindowPlacement(w, &p)) return 0;
    RECT r = p.rcNormalPosition;
    out[0] = r.left;
    out[1] = r.top;
    out[2] = r.right - r.left;
    out[3] = r.bottom - r.top;
    out[4] = p.showCmd == SW_SHOWMAXIMIZED || (p.showCmd == SW_SHOWMINIMIZED && (p.flags & WPF_RESTORETOMAXIMIZED));
    return 1;
}

// Refused when no display shows the title bar there any more: the window could not be moved back.
uint32_t cw_place(uint64_t host, int32_t x, int32_t y, int32_t width, int32_t height, uint32_t maximized) {
    HWND w = blood_win_hwnd_for_host(host);
    WINDOWPLACEMENT p = {.length = sizeof p};
    RECT bar = {x + width / 4, y + 8, x + width - width / 4, y + 32};
    if (!w || !MonitorFromRect(&bar, MONITOR_DEFAULTTONULL) || !GetWindowPlacement(w, &p)) return 0;
    p.flags = 0;
    p.showCmd = maximized ? SW_SHOWMAXIMIZED : SW_SHOWNORMAL;
    p.rcNormalPosition = (RECT){x, y, x + width, y + height};
    return SetWindowPlacement(w, &p) != 0;
}