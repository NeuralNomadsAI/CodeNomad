// Files the user hands over: the system's open dialog, and the files or the picture on the clipboard.
// Each answer is a handle to bytes, 0 for none: paths come one after another, each ended by a zero.
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

typedef struct {
    size_t len;
    uint8_t data[];
} Bytes;

uint64_t cnh_bytes_len(uint64_t handle) { return handle ? ((Bytes *)(uintptr_t)handle)->len : 0; }

// Copies the bytes and frees them.
bool cnh_bytes_take(uint64_t handle, uint8_t *out, size_t cap) {
    Bytes *b = (Bytes *)(uintptr_t)handle;
    bool fits = b && cap >= b->len;
    if (fits) memcpy(out, b->data, b->len);
    free(b);
    return fits;
}

#ifdef _WIN32
#include <windows.h>
#include <commdlg.h>
#include <objbase.h>
#include <shellapi.h>

static Bytes *bytes(size_t len) {
    Bytes *b = malloc(sizeof(Bytes) + len);
    if (b) b->len = len;
    return b;
}

// Adds a path of two halves to the list; either may be empty.
static bool add(Bytes **list, const wchar_t *folder, const wchar_t *name) {
    wchar_t path[4096];
    size_t n = wcslen(folder);
    const wchar_t *gap = n && *name && folder[n - 1] != L'\\' ? L"\\" : L"";
    if (n + wcslen(name) + 2 > 4096) return false;
    wcscpy(path, folder);
    wcscat(path, gap);
    wcscat(path, name);
    int size = WideCharToMultiByte(CP_UTF8, 0, path, -1, NULL, 0, NULL, NULL);
    size_t old = *list ? (*list)->len : 0;
    Bytes *grown = size > 0 ? realloc(*list, sizeof(Bytes) + old + (size_t)size) : NULL;
    if (!grown) return false;
    WideCharToMultiByte(CP_UTF8, 0, path, -1, (char *)grown->data + old, size, NULL, NULL);
    grown->len = old + (size_t)size;
    *list = grown;
    return true;
}

// The window in front, when it is this program's.
int64_t cnh_foreground_window(void);

uint64_t cnh_files_pick(void) {
    enum { ROOM = 65536 };
    wchar_t *names = calloc(ROOM, sizeof(wchar_t));
    if (!names) return 0;
    bool com = SUCCEEDED(CoInitializeEx(NULL, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE));
    OPENFILENAMEW o = {.lStructSize = sizeof o, .hwndOwner = (HWND)(intptr_t)cnh_foreground_window(), .lpstrFile = names, .nMaxFile = ROOM};
    o.Flags = OFN_EXPLORER | OFN_ALLOWMULTISELECT | OFN_FILEMUSTEXIST | OFN_HIDEREADONLY | OFN_NOCHANGEDIR;
    Bytes *list = NULL;
    if (GetOpenFileNameW(&o)) {
        // One file is a whole path; several are a folder, then each name.
        const wchar_t *name = names + wcslen(names) + 1;
        if (!*name) add(&list, names, L"");
        for (; *name; name += wcslen(name) + 1) add(&list, names, name);
    }
    if (com) CoUninitialize();
    free(names);
    return (uint64_t)(uintptr_t)list;
}

// Where to save, proposing `name`. The system asks before a file is replaced.
uint64_t cnh_files_save(const uint8_t *name, size_t len) {
    wchar_t path[4096] = {0}, ending[32] = {0};
    if (len && !MultiByteToWideChar(CP_UTF8, 0, (const char *)name, (int)len, path, 4095)) return 0;
    const wchar_t *dot = wcsrchr(path, L'.');
    if (dot) wcsncpy(ending, dot + 1, 31);
    bool com = SUCCEEDED(CoInitializeEx(NULL, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE));
    OPENFILENAMEW o = {.lStructSize = sizeof o, .hwndOwner = (HWND)(intptr_t)cnh_foreground_window(), .lpstrFile = path, .nMaxFile = 4096};
    o.Flags = OFN_EXPLORER | OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST | OFN_HIDEREADONLY | OFN_NOCHANGEDIR;
    // "*.png\0*.png\0\0": the type box would be empty without it.
    wchar_t types[72] = {0};
    if (*ending) {
        o.lpstrDefExt = ending;
        wcscpy(types, L"*.");
        wcscat(types, ending);
        size_t n = wcslen(types);
        wcscpy(types + n + 1, types);
        o.lpstrFilter = types;
    }
    Bytes *list = NULL;
    if (GetSaveFileNameW(&o)) add(&list, path, L"");
    if (com) CoUninitialize();
    return (uint64_t)(uintptr_t)list;
}

// Another program may hold the clipboard for a moment.
static bool clipboard(void) {
    for (int i = 0; i < 10; i++) {
        if (OpenClipboard(NULL)) return true;
        Sleep(20);
    }
    return false;
}

uint64_t cnh_clip_files(void) {
    if (!IsClipboardFormatAvailable(CF_HDROP) || !clipboard()) return 0;
    Bytes *list = NULL;
    HDROP drop = (HDROP)GetClipboardData(CF_HDROP);
    UINT count = drop ? DragQueryFileW(drop, 0xffffffff, NULL, 0) : 0;
    for (UINT i = 0; i < count; i++) {
        wchar_t path[4096];
        if (DragQueryFileW(drop, i, path, 4096)) add(&list, path, L"");
    }
    CloseClipboard();
    return (uint64_t)(uintptr_t)list;
}

// The flat GDI+ interface; its own headers are C++ only.
typedef struct {
    UINT32 version;
    void *debug;
    BOOL no_thread, no_codecs;
} GdiplusInput;
int WINAPI GdiplusStartup(ULONG_PTR *token, const GdiplusInput *input, void *output);
void WINAPI GdiplusShutdown(ULONG_PTR token);
int WINAPI GdipCreateBitmapFromHBITMAP(HBITMAP bitmap, HPALETTE palette, void **image);
int WINAPI GdipSaveImageToStream(void *image, IStream *stream, const CLSID *encoder, const void *options);
int WINAPI GdipDisposeImage(void *image);

static Bytes *encoded(HBITMAP bitmap) {
    static const CLSID PNG = {0x557cf406, 0x1a04, 0x11d3, {0x9a, 0x73, 0x00, 0x00, 0xf8, 0x1e, 0xf3, 0x2e}};
    GdiplusInput input = {.version = 1};
    ULONG_PTR token = 0;
    void *image = NULL;
    IStream *stream = NULL;
    Bytes *out = NULL;
    if (GdiplusStartup(&token, &input, NULL)) return NULL;
    if (!GdipCreateBitmapFromHBITMAP(bitmap, NULL, &image) && SUCCEEDED(CreateStreamOnHGlobal(NULL, TRUE, &stream)) && !GdipSaveImageToStream(image, stream, &PNG, NULL)) {
        STATSTG stat = {0};
        LARGE_INTEGER start = {0};
        ULONG got = 0;
        if (SUCCEEDED(stream->lpVtbl->Stat(stream, &stat, STATFLAG_NONAME)) && SUCCEEDED(stream->lpVtbl->Seek(stream, start, STREAM_SEEK_SET, NULL)) && (out = bytes((size_t)stat.cbSize.QuadPart)))
            if (FAILED(stream->lpVtbl->Read(stream, out->data, (ULONG)out->len, &got)) || got != out->len) {
                free(out);
                out = NULL;
            }
    }
    if (stream) stream->lpVtbl->Release(stream);
    if (image) GdipDisposeImage(image);
    GdiplusShutdown(token);
    return out;
}

// The picture as a PNG: the program's own when it gave one.
uint64_t cnh_clip_png(void) {
    UINT png = RegisterClipboardFormatW(L"PNG");
    if ((!IsClipboardFormatAvailable(png) && !IsClipboardFormatAvailable(CF_BITMAP)) || !clipboard()) return 0;
    Bytes *out = NULL;
    HANDLE held = IsClipboardFormatAvailable(png) ? GetClipboardData(png) : NULL;
    const void *data = held ? GlobalLock(held) : NULL;
    if (data) {
        if ((out = bytes(GlobalSize(held)))) memcpy(out->data, data, out->len);
        GlobalUnlock(held);
    }
    if (!out) {
        HBITMAP bitmap = (HBITMAP)GetClipboardData(CF_BITMAP);
        if (bitmap) out = encoded(bitmap);
    }
    CloseClipboard();
    return (uint64_t)(uintptr_t)out;
}
#else
uint64_t cnh_files_pick(void) { return 0; }
uint64_t cnh_files_save(const uint8_t *name, size_t len) { return (void)name, (void)len, 0; }
uint64_t cnh_clip_files(void) { return 0; }
uint64_t cnh_clip_png(void) { return 0; }
#endif
