// File identity (../file_stamp.blood), sleep prevention and voice typing (../desktop.blood).
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#ifdef _WIN32
#include <windows.h>
#include <commdlg.h>
#include <shellapi.h>

#define MAX_PATH_UNITS 4096

static bool wide_path(const uint8_t *path, size_t len, wchar_t out[MAX_PATH_UNITS]) {
    int n = len && len < MAX_PATH_UNITS
                ? MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, (const char *)path, (int)len, out, MAX_PATH_UNITS - 1)
                : 0;
    out[n] = 0;
    return n > 0 && wcslen(out) == (size_t)n;
}

static HANDLE attributes_of(const uint8_t *path, size_t len, BY_HANDLE_FILE_INFORMATION *info) {
    wchar_t wide[MAX_PATH_UNITS];
    if (!wide_path(path, len, wide)) return INVALID_HANDLE_VALUE;
    HANDLE file = CreateFileW(wide, FILE_READ_ATTRIBUTES, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, NULL,
                              OPEN_EXISTING, FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS, NULL);
    if (file != INVALID_HANDLE_VALUE &&
        (!GetFileInformationByHandle(file, info) || (info->dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT))) {
        CloseHandle(file);
        return INVALID_HANDLE_VALUE;
    }
    return file;
}

bool cnh_plain_directory(const uint8_t *path, size_t len) {
    BY_HANDLE_FILE_INFORMATION info;
    HANDLE file = attributes_of(path, len, &info);
    if (file == INVALID_HANDLE_VALUE) return false;
    CloseHandle(file);
    return (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) != 0;
}

// `dev:ino:size:mtimeNs:ctimeNs` as Node's `hex-files.mjs`; 0 for anything but a plain file.
size_t cnh_file_stamp(const uint8_t *path, size_t len, uint8_t *out, size_t cap, uint64_t *size) {
    BY_HANDLE_FILE_INFORMATION info;
    FILE_BASIC_INFO basic;
    HANDLE file = attributes_of(path, len, &info);
    if (file == INVALID_HANDLE_VALUE) return 0;
    bool ok = !(info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) &&
              GetFileInformationByHandleEx(file, FileBasicInfo, &basic, sizeof basic);
    CloseHandle(file);
    if (!ok) return 0;
    // FILETIME ticks to Unix nanoseconds: exact, as they fit 100 ns units until 2262.
    const int64_t epoch = 116444736000000000;
    *size = (uint64_t)info.nFileSizeHigh << 32 | info.nFileSizeLow;
    int n = snprintf((char *)out, cap, "%lu:%llu:%llu:%lld:%lld", info.dwVolumeSerialNumber,
                     (unsigned long long)info.nFileIndexHigh << 32 | info.nFileIndexLow, (unsigned long long)*size,
                     (long long)((basic.LastWriteTime.QuadPart - epoch) * 100),
                     (long long)((basic.ChangeTime.QuadPart - epoch) * 100));
    return n > 0 && (size_t)n < cap ? (size_t)n : 0;
}

// A power request is owned by its handle, not by the calling thread.
uint64_t cnh_wake_acquire(const uint8_t *reason, size_t len, bool display) {
    wchar_t text[256] = {0};
    if (len) MultiByteToWideChar(CP_UTF8, 0, (const char *)reason, (int)(len < 255 ? len : 255), text, 255);
    REASON_CONTEXT context = {.Version = POWER_REQUEST_CONTEXT_VERSION, .Flags = POWER_REQUEST_CONTEXT_SIMPLE_STRING};
    context.Reason.SimpleReasonString = text;
    HANDLE request = PowerCreateRequest(&context);
    if (request == INVALID_HANDLE_VALUE) return 0;
    if (PowerSetRequest(request, PowerRequestSystemRequired) &&
        (!display || PowerSetRequest(request, PowerRequestDisplayRequired)))
        return (uint64_t)(uintptr_t)request;
    CloseHandle(request);
    return 0;
}

void cnh_wake_release(uint64_t handle) { CloseHandle((HANDLE)(uintptr_t)handle); }

// The window in front when it is one of this process's, else 0.
int64_t cnh_foreground_window(void) {
    DWORD owner = 0;
    HWND front = GetForegroundWindow();
    GetWindowThreadProcessId(front, &owner);
    return owner == GetCurrentProcessId() ? (int64_t)(intptr_t)front : 0;
}

// Shows the open dialog over this process's window for files of one extension; 0 when cancelled.
size_t cnh_pick_file(const uint8_t *title, size_t title_len, const uint8_t *ext, size_t ext_len, uint8_t *out, size_t cap) {
    wchar_t heading[256] = {0}, kind[32] = {0}, filter[80] = {0}, path[MAX_PATH_UNITS] = {0};
    if (title_len) MultiByteToWideChar(CP_UTF8, 0, (const char *)title, (int)(title_len < 80 ? title_len : 80), heading, 255);
    if (!ext_len || ext_len > 16 || !MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, (const char *)ext, (int)ext_len, kind, 31))
        return 0;
    // A name, a NUL, a pattern, and two NUL.
    int name = swprintf(filter, 32, L"*.%ls", kind);
    swprintf(filter + name + 1, 32, L"*.%ls", kind);
    OPENFILENAMEW ask = {.lStructSize = sizeof ask, .hwndOwner = (HWND)(intptr_t)cnh_foreground_window(), .lpstrFilter = filter,
                         .lpstrFile = path, .nMaxFile = MAX_PATH_UNITS, .lpstrTitle = heading,
                         .Flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_HIDEREADONLY | OFN_NOCHANGEDIR | OFN_DONTADDTORECENT};
    if (!GetOpenFileNameW(&ask)) return 0;
    int n = WideCharToMultiByte(CP_UTF8, WC_ERR_INVALID_CHARS, path, -1, (char *)out, (int)cap, NULL, NULL);
    return n > 1 ? (size_t)n - 1 : 0;
}

// Hands a web address to the program chosen for it. A refusal is answered, not shown.
int32_t cnh_open_url(const uint8_t *url, size_t len) {
    wchar_t wide[8300];
    int n = len && len < 8192 * 4 ? MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, (const char *)url, (int)len, wide, 8299) : 0;
    if (n <= 0) return 0;
    wide[n] = 0;
    SHELLEXECUTEINFOW ask = {.cbSize = sizeof ask, .fMask = SEE_MASK_FLAG_NO_UI, .lpVerb = L"open", .lpFile = wide, .nShow = SW_SHOWNORMAL};
    return ShellExecuteExW(&ask) ? 1 : 0;
}

// Sends Win+H. -1: nothing sent, try again (a modifier is held or another application is in
// front); 0: Windows refused the input; 1: sent.
int32_t cnh_voice_typing(void) {
    static const int modifiers[] = {VK_SHIFT, VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN};
    if (!cnh_foreground_window()) return -1;
    for (size_t i = 0; i < sizeof modifiers / sizeof *modifiers; i++)
        if (GetAsyncKeyState(modifiers[i]) < 0) return -1;
    INPUT chord[4] = {{.type = INPUT_KEYBOARD, .ki = {.wVk = VK_LWIN}},
                      {.type = INPUT_KEYBOARD, .ki = {.wVk = 'H'}},
                      {.type = INPUT_KEYBOARD, .ki = {.wVk = 'H', .dwFlags = KEYEVENTF_KEYUP}},
                      {.type = INPUT_KEYBOARD, .ki = {.wVk = VK_LWIN, .dwFlags = KEYEVENTF_KEYUP}}};
    UINT sent = SendInput(4, chord, sizeof *chord);
    if (sent && sent < 4) SendInput(2, chord + 2, sizeof *chord);  // never leave a key down
    return sent == 4;
}

#else
#include <sys/stat.h>

#ifdef __APPLE__
#define MTIME st_mtimespec
#define CTIME st_ctimespec
#else
#define MTIME st_mtim
#define CTIME st_ctim
#endif

static bool stat_path(const uint8_t *path, size_t len, struct stat *out) {
    char name[4096];
    if (!len || len >= sizeof name || memchr(path, 0, len)) return false;
    memcpy(name, path, len);
    name[len] = 0;
    return lstat(name, out) == 0;
}

bool cnh_plain_directory(const uint8_t *path, size_t len) {
    struct stat st;
    return stat_path(path, len, &st) && S_ISDIR(st.st_mode);
}

size_t cnh_file_stamp(const uint8_t *path, size_t len, uint8_t *out, size_t cap, uint64_t *size) {
    struct stat st;
    if (!stat_path(path, len, &st) || !S_ISREG(st.st_mode)) return 0;
    *size = (uint64_t)st.st_size;
    int n = snprintf((char *)out, cap, "%llu:%llu:%llu:%lld:%lld", (unsigned long long)st.st_dev,
                     (unsigned long long)st.st_ino, (unsigned long long)st.st_size,
                     (long long)st.MTIME.tv_sec * 1000000000 + st.MTIME.tv_nsec,
                     (long long)st.CTIME.tv_sec * 1000000000 + st.CTIME.tv_nsec);
    return n > 0 && (size_t)n < cap ? (size_t)n : 0;
}

// Linux and macOS hold sleep off with a child process (desktop.blood).
uint64_t cnh_wake_acquire(const uint8_t *reason, size_t len, bool display) { return (void)reason, (void)len, (void)display, 0; }
void cnh_wake_release(uint64_t handle) { (void)handle; }
int64_t cnh_foreground_window(void) { return 0; }
int32_t cnh_voice_typing(void) { return -1; }
size_t cnh_pick_file(const uint8_t *title, size_t title_len, const uint8_t *ext, size_t ext_len, uint8_t *out, size_t cap) {
    return (void)title, (void)title_len, (void)ext, (void)ext_len, (void)out, (void)cap, 0;
}
int32_t cnh_open_url(const uint8_t *url, size_t len) { return (void)url, (void)len, 0; }
#endif
