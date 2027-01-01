// This process's window: raise, place, taskbar badge.
#include <windows.h>
#include <shobjidl.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <wchar.h>

typedef struct {
    const wchar_t *title;
    HWND found;
} Find;

static BOOL CALLBACK match(HWND w, LPARAM p) {
    Find *f = (Find *)p;
    DWORD pid = 0;
    wchar_t text[256] = {0};
    GetWindowThreadProcessId(w, &pid);
    if (pid != GetCurrentProcessId() || !IsWindowVisible(w) || GetWindow(w, GW_OWNER)) return TRUE;
    GetWindowTextW(w, text, 256);
    if (wcscmp(text, f->title)) return TRUE;
    f->found = w;
    return FALSE;
}

static bool wide(const uint8_t *text, size_t len, wchar_t *out, int cap) {
    int n = len ? MultiByteToWideChar(CP_UTF8, 0, (const char *)text, (int)len, out, cap - 1) : 0;
    out[n] = 0;
    return !len || n > 0;
}

static HWND window(const uint8_t *title, size_t len) {
    wchar_t name[256];
    if (!wide(title, len, name, 256)) return NULL;
    Find f = {name, NULL};
    EnumWindows(match, (LPARAM)&f);
    return f.found;
}

bool cnh_window_raise(const uint8_t *title, size_t len) {
    HWND w = window(title, len);
    if (!w) return false;
    if (IsIconic(w)) ShowWindowAsync(w, SW_RESTORE);
    return SetForegroundWindow(w);
}

// out: left, top, width, height, maximized, in the coordinates SetWindowPlacement takes back.
bool cnh_window_placement(const uint8_t *title, size_t len, int32_t *out, size_t n) {
    HWND w = window(title, len);
    WINDOWPLACEMENT p = {.length = sizeof p};
    if (!w || n < 5 || !GetWindowPlacement(w, &p)) return false;
    RECT r = p.rcNormalPosition;
    out[0] = r.left;
    out[1] = r.top;
    out[2] = r.right - r.left;
    out[3] = r.bottom - r.top;
    out[4] = p.showCmd == SW_SHOWMAXIMIZED || (p.showCmd == SW_SHOWMINIMIZED && (p.flags & WPF_RESTORETOMAXIMIZED));
    return true;
}

// Refused when no display shows the rectangle any more.
bool cnh_window_place(const uint8_t *title, size_t len, int32_t x, int32_t y, int32_t width, int32_t height, bool maximized) {
    HWND w = window(title, len);
    WINDOWPLACEMENT p = {.length = sizeof p};
    RECT r = {x, y, x + width, y + height};
    if (!w || !MonitorFromRect(&r, MONITOR_DEFAULTTONULL) || !GetWindowPlacement(w, &p)) return false;
    p.flags = 0;
    p.showCmd = maximized ? SW_SHOWMAXIMIZED : SW_SHOWNORMAL;
    p.rcNormalPosition = r;
    return SetWindowPlacement(w, &p);
}

// A red disc with the count, "9+" beyond one digit.
static HICON disc(uint32_t count) {
    enum { SIDE = 32 };
    BITMAPINFO info = {.bmiHeader = {sizeof(BITMAPINFOHEADER), SIDE, -SIDE, 1, 32, BI_RGB, 0, 0, 0, 0, 0}};
    uint32_t *pixels = NULL;
    HDC dc = CreateCompatibleDC(NULL);
    HBITMAP color = CreateDIBSection(dc, &info, DIB_RGB_COLORS, (void **)&pixels, NULL, 0);
    HBITMAP mask = CreateBitmap(SIDE, SIDE, 1, 1, NULL);
    HICON icon = NULL;
    if (dc && color && mask) {
        HGDIOBJ old = SelectObject(dc, color);
        HFONT font = CreateFontW(count > 9 ? -18 : -22, 0, 0, 0, FW_BOLD, 0, 0, 0, DEFAULT_CHARSET, 0, 0, ANTIALIASED_QUALITY, 0, L"Segoe UI");
        HGDIOBJ previous = SelectObject(dc, font);
        for (int y = 0; y < SIDE; y++)
            for (int x = 0; x < SIDE; x++) {
                int dx = 2 * x + 1 - SIDE, dy = 2 * y + 1 - SIDE;
                pixels[y * SIDE + x] = dx * dx + dy * dy <= SIDE * SIDE ? 0x00c62828 : 0;
            }
        wchar_t text[4];
        if (count > 9)
            wcscpy_s(text, 4, L"9+");
        else
            swprintf_s(text, 4, L"%u", count);
        RECT r = {0, 0, SIDE, SIDE};
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, RGB(255, 255, 255));
        DrawTextW(dc, text, -1, &r, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        GdiFlush();
        // GDI leaves alpha at zero: opaque inside the disc.
        for (int i = 0; i < SIDE * SIDE; i++)
            if (pixels[i] & 0x00ffffff) pixels[i] |= 0xff000000;
        SelectObject(dc, previous);
        SelectObject(dc, old);
        DeleteObject(font);
        ICONINFO parts = {.fIcon = TRUE, .hbmMask = mask, .hbmColor = color};
        icon = CreateIconIndirect(&parts);
    }
    if (mask) DeleteObject(mask);
    if (color) DeleteObject(color);
    if (dc) DeleteDC(dc);
    return icon;
}

// Zero clears the overlay. `label` is what a screen reader says.
bool cnh_window_badge(const uint8_t *title, size_t len, uint32_t count, const uint8_t *label, size_t label_len) {
    HWND w = window(title, len);
    wchar_t text[128];
    if (!w || !wide(label, label_len, text, 128)) return false;
    HRESULT init = CoInitializeEx(NULL, COINIT_APARTMENTTHREADED);
    ITaskbarList3 *bar = NULL;
    bool done = false;
    if (SUCCEEDED(CoCreateInstance(&CLSID_TaskbarList, NULL, CLSCTX_INPROC_SERVER, &IID_ITaskbarList3, (void **)&bar))) {
        HICON icon = count ? disc(count) : NULL;
        if (SUCCEEDED(bar->lpVtbl->HrInit(bar)) && (!count || icon))
            done = SUCCEEDED(bar->lpVtbl->SetOverlayIcon(bar, w, icon, text));
        if (icon) DestroyIcon(icon);
        bar->lpVtbl->Release(bar);
    }
    if (SUCCEEDED(init)) CoUninitialize();
    return done;
}
