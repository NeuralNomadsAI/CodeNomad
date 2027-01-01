// This process's window: raise, taskbar badge, own caption.
#include <windows.h>
#include <shobjidl.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <stdio.h>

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

// The digit keys (bit n-1 for key n) which type AZERTY's character unshifted in `layout`.
static uint32_t digit_row(HKL layout) {
    static const wchar_t row[] = L"&\u00e9\"'(-\u00e8_\u00e7";
    uint32_t keys = 0;
    // VkKeyScanExW gives the key in the low byte and the modifiers above, so a bare digit is unshifted.
    for (int i = 0; i < 9; i++)
        if (VkKeyScanExW(row[i], layout) == '1' + i) keys |= 1u << i;
    return keys;
}

// What the two keys right of P type without modifiers in `layout`, the second one 16 bits higher: [ and ] in QWERTY,
// ^ and $ in AZERTY. 0 when one types nothing.
static uint32_t bracket_keys(HKL layout) {
    uint32_t keys[2];
    for (int i = 0; i < 2; i++) {
        // The high bit marks an accent waiting for its letter.
        keys[i] = MapVirtualKeyExW(MapVirtualKeyExW(0x1A + i, MAPVK_VSC_TO_VK, layout), MAPVK_VK_TO_CHAR, layout) & 0xFFFF;
        if (keys[i] <= 32) return 0;
    }
    return keys[0] | keys[1] << 16;
}

static BOOL CALLBACK own_thread(HWND w, LPARAM p) {
    DWORD pid = 0, thread = GetWindowThreadProcessId(w, &pid);
    if (pid != GetCurrentProcessId() || !IsWindowVisible(w) || GetWindow(w, GW_OWNER)) return TRUE;
    *(DWORD *)p = thread;
    return FALSE;
}

// A layout belongs to a thread: the window's, whoever asks.
void cnh_window_prefer_x11(void) {}

static uint32_t of_window(uint32_t (*read)(HKL)) {
    DWORD thread = 0;
    EnumWindows(own_thread, (LPARAM)&thread);
    return thread ? read(GetKeyboardLayout(thread)) : 0;
}

uint32_t cnh_window_digit_row(void) { return of_window(digit_row); }
uint32_t cnh_window_bracket_keys(void) { return of_window(bracket_keys); }

// The same for the layout named `id`, such as 0000040C, loaded without making it the current one.
static uint32_t of_layout(const uint8_t *id, size_t len, uint32_t (*read)(HKL)) {
    wchar_t name[16];
    HKL held[64];
    int n = GetKeyboardLayoutList(64, held);
    if (!wide(id, len, name, 16)) return 0;
    HKL layout = LoadKeyboardLayoutW(name, KLF_NOTELLSHELL);
    if (!layout) return 0;
    uint32_t keys = read(layout);
    for (int i = 0; i < n; i++)
        if (held[i] == layout) return keys;
    UnloadKeyboardLayout(layout);
    return keys;
}

uint32_t cnh_layout_digit_row(const uint8_t *id, size_t len) { return of_layout(id, len, digit_row); }
uint32_t cnh_layout_bracket_keys(const uint8_t *id, size_t len) { return of_layout(id, len, bracket_keys); }

bool cnh_window_raise(const uint8_t *title, size_t len) {
    HWND w = window(title, len);
    if (!w) return false;
    if (IsIconic(w)) ShowWindowAsync(w, SW_RESTORE);
    return SetForegroundWindow(w);
}

// A window that draws its own caption keeps the system's resizing, moving, snapping and Snap Layouts.
typedef struct {
    WNDPROC next;
    RECT drag, maximize;  // client pixels
} Frame;

static const wchar_t FRAME[] = L"cnh.frame";

static LONG resize_border(HWND w) {
    UINT dpi = GetDpiForWindow(w);
    return GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
}

static bool over_maximize(HWND w, const Frame *f) {
    POINT at;
    return GetCursorPos(&at) && ScreenToClient(w, &at) && PtInRect(&f->maximize, at);
}

static LRESULT CALLBACK framed(HWND w, UINT message, WPARAM wp, LPARAM lp) {
    Frame *f = GetPropW(w, FRAME);
    WNDPROC next = f->next;
    switch (message) {
    case WM_NCCALCSIZE: {
        if (!wp || !(GetWindowLongW(w, GWL_STYLE) & WS_CAPTION)) break;
        RECT *client = &((NCCALCSIZE_PARAMS *)lp)->rgrc[0];
        LONG top = client->top;
        LRESULT done = CallWindowProcW(next, w, message, wp, lp);
        // Maximized, the window overhangs the screen by its border.
        client->top = top + (IsZoomed(w) ? resize_border(w) : 0);
        return done;
    }
    case WM_NCHITTEST: {
        LRESULT hit = CallWindowProcW(next, w, message, wp, lp);
        if (hit != HTCLIENT) return hit;
        POINT at = {(short)LOWORD(lp), (short)HIWORD(lp)};
        RECT client;
        ScreenToClient(w, &at);
        GetClientRect(w, &client);
        LONG border = resize_border(w);
        if (!IsZoomed(w) && (GetWindowLongW(w, GWL_STYLE) & WS_CAPTION) && at.y < border)
            return at.x < border ? HTTOPLEFT : at.x >= client.right - border ? HTTOPRIGHT : HTTOP;
        if (PtInRect(&f->maximize, at)) return HTMAXBUTTON;
        return PtInRect(&f->drag, at) ? HTCAPTION : HTCLIENT;
    }
    // Windows shows Snap Layouts over HTMAXBUTTON; the button itself is the application's.
    case WM_NCMOUSEMOVE:
    case WM_NCLBUTTONDOWN:
    case WM_NCLBUTTONDBLCLK:
    case WM_NCLBUTTONUP: {
        if (wp != HTMAXBUTTON) break;
        POINT at = {(short)LOWORD(lp), (short)HIWORD(lp)};
        ScreenToClient(w, &at);
        UINT same = message == WM_NCMOUSEMOVE ? WM_MOUSEMOVE : message == WM_NCLBUTTONUP ? WM_LBUTTONUP : WM_LBUTTONDOWN;
        SendMessageW(w, same, message == WM_NCMOUSEMOVE || message == WM_NCLBUTTONUP ? 0 : MK_LBUTTON, MAKELPARAM(at.x, at.y));
        // The default handling would track a caption button that isn't there.
        if (message != WM_NCMOUSEMOVE) return 0;
        break;
    }
    case WM_MOUSELEAVE:
        // The pointer only entered the part Windows takes for its own maximize button.
        if (over_maximize(w, f)) return 0;
        break;
    case WM_NCDESTROY:
        SetWindowLongPtrW(w, GWLP_WNDPROC, (LONG_PTR)next);
        RemovePropW(w, FRAME);
        free(f);
        break;
    }
    return CallWindowProcW(next, w, message, wp, lp);
}

// rects: drag x, y, width, height, maximize button the same, then the window's width, all in the
// application's units. Called on the window's own thread, again whenever they change.
bool cnh_window_frame(uint64_t window, const int32_t *rects, size_t n) {
    HWND w = (HWND)(uintptr_t)window;
    RECT client;
    if (n < 9 || rects[8] <= 0 || !IsWindow(w) || !GetClientRect(w, &client) || !client.right) return false;
    Frame *f = GetPropW(w, FRAME);
    bool fresh = !f;
    if (fresh && (!(f = calloc(1, sizeof *f)) || !SetPropW(w, FRAME, f))) {
        free(f);
        return false;
    }
    RECT *out[2] = {&f->drag, &f->maximize};
    for (int i = 0; i < 2; i++) {
        const int32_t *r = rects + 4 * i;
        *out[i] = (RECT){MulDiv(r[0], client.right, rects[8]), MulDiv(r[1], client.right, rects[8]),
                         MulDiv(r[0] + r[2], client.right, rects[8]), MulDiv(r[1] + r[3], client.right, rects[8])};
    }
    if (fresh) {
        f->next = (WNDPROC)GetWindowLongPtrW(w, GWLP_WNDPROC);
        SetWindowLongPtrW(w, GWLP_WNDPROC, (LONG_PTR)framed);
        SetWindowPos(w, NULL, 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
    }
    return true;
}

// 0 minimizes, 1 maximizes or restores, 2 closes: what the system's own buttons ask.
bool cnh_window_command(uint64_t window, uint32_t command) {
    HWND w = (HWND)(uintptr_t)window;
    if (command > 2 || !IsWindow(w)) return false;
    WPARAM ask = command == 0 ? SC_MINIMIZE : command == 2 ? SC_CLOSE : IsZoomed(w) ? SC_RESTORE : SC_MAXIMIZE;
    return PostMessageW(w, WM_SYSCOMMAND, ask, 0);
}

bool cnh_window_maximized(uint64_t window) { return IsZoomed((HWND)(uintptr_t)window); }

// at: the pointer's x and y, then 1 once they are known.
uint64_t cnh_window_pointed(int32_t *at, size_t n) {
    POINT p;
    DWORD pid = 0;
    if (n < 3 || !GetCursorPos(&p)) return 0;
    at[0] = p.x;
    at[1] = p.y;
    at[2] = 1;
    HWND w = GetAncestor(WindowFromPoint(p), GA_ROOT);
    if (w) GetWindowThreadProcessId(w, &pid);
    return pid == GetCurrentProcessId() ? (uint64_t)(uintptr_t)w : 0;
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
