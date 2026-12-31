// Win32 behind the per-user install (../install.blood). Elsewhere these only satisfy the linker.
// Strings are UTF-8 with lengths; a returned length of 0 means nothing.
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef _WIN32
#define COBJMACROS
#include <winsock2.h>
#include <windows.h>
#include <knownfolders.h>
#include <shellapi.h>
#include <shlobj.h>
#include <shobjidl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <tlhelp32.h>

#define UNITS 4096

static bool wide(const uint8_t *utf8, size_t len, wchar_t *out, int cap) {
    int n = len && len < (size_t)cap ? MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, (const char *)utf8, (int)len, out, cap - 1) : 0;
    out[n] = 0;
    return (n > 0 || !len) && wcslen(out) == (size_t)n;
}

static size_t narrow(const wchar_t *text, int len, uint8_t *out, size_t cap) {
    int n = len ? WideCharToMultiByte(CP_UTF8, 0, text, len, (char *)out, (int)cap, NULL, NULL) : 0;
    return n > 0 ? (size_t)n : 0;
}

static size_t narrow_z(const wchar_t *text, uint8_t *out, size_t cap) { return narrow(text, (int)wcslen(text), out, cap); }

// 0 programs, 1 desktop, 2 roaming data, 3 user programs, 4 local data, 5 profile; the rest are
// only ever protected from deletion.
size_t cnh_known_folder(uint32_t which, uint8_t *out, size_t cap) {
    const KNOWNFOLDERID *ids[] = {&FOLDERID_Programs, &FOLDERID_Desktop, &FOLDERID_RoamingAppData,
                                  &FOLDERID_UserProgramFiles, &FOLDERID_LocalAppData, &FOLDERID_Profile,
                                  &FOLDERID_ProgramFiles, &FOLDERID_ProgramFilesX86, &FOLDERID_Windows, &FOLDERID_Public,
                                  &FOLDERID_SkyDrive, &FOLDERID_Pictures, &FOLDERID_Music, &FOLDERID_Videos,
                                  &FOLDERID_Documents, &FOLDERID_Downloads};
    PWSTR path = NULL;
    size_t n = 0;
    // KF_FLAG_DONT_VERIFY: the configured path, even before it exists.
    if (which < sizeof ids / sizeof *ids && SUCCEEDED(SHGetKnownFolderPath(ids[which], KF_FLAG_DONT_VERIFY, NULL, &path)))
        n = narrow_z(path, out, cap);
    CoTaskMemFree(path);
    return n;
}

// An existing path as the disk names it (long names, junctions and links followed), without `\\?\`.
size_t cnh_real_path(const uint8_t *path, size_t len, uint8_t *out, size_t cap) {
    wchar_t name[UNITS], full[UNITS];
    if (!wide(path, len, name, UNITS)) return 0;
    HANDLE file = CreateFileW(name, 0, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, NULL, OPEN_EXISTING,
                              FILE_FLAG_BACKUP_SEMANTICS, NULL);
    if (file == INVALID_HANDLE_VALUE) return 0;
    DWORD n = GetFinalPathNameByHandleW(file, full, UNITS, VOLUME_NAME_DOS);
    CloseHandle(file);
    if (!n || n >= UNITS) return 0;
    const wchar_t *plain = full;
    if (!wcsncmp(full, L"\\\\?\\UNC\\", 8)) {
        full[6] = L'\\';  // `\\?\UNC\share` becomes `\\share`
        plain = full + 6;
    } else if (!wcsncmp(full, L"\\\\?\\", 4)) {
        plain = full + 4;
    }
    return narrow_z(plain, out, cap);
}

// A junction, a symbolic link or another reparse point.
bool cnh_is_link(const uint8_t *path, size_t len) {
    wchar_t name[UNITS];
    if (!wide(path, len, name, UNITS)) return false;
    DWORD attributes = GetFileAttributesW(name);
    return attributes != INVALID_FILE_ATTRIBUTES && (attributes & FILE_ATTRIBUTE_REPARSE_POINT);
}

// Registry, under HKCU. Each returns a Windows error code.
int32_t cnh_reg_get(const uint8_t *key, size_t key_len, const uint8_t *name, size_t name_len, uint32_t *kind, uint8_t *out,
                    size_t cap, uint32_t *len) {
    wchar_t k[512], v[256];
    if (!wide(key, key_len, k, 512) || !wide(name, name_len, v, 256)) return ERROR_INVALID_PARAMETER;
    DWORD size = (DWORD)cap, type = 0;
    LSTATUS status = RegGetValueW(HKEY_CURRENT_USER, k, v, RRF_RT_ANY | RRF_NOEXPAND, &type, out, &size);
    *kind = type;
    *len = status == ERROR_SUCCESS ? size : 0;
    return (int32_t)status;
}

int32_t cnh_reg_set(const uint8_t *key, size_t key_len, const uint8_t *name, size_t name_len, uint32_t kind,
                    const uint8_t *data, size_t len) {
    wchar_t k[512], v[256];
    if (!wide(key, key_len, k, 512) || !wide(name, name_len, v, 256) || len > MAXDWORD) return ERROR_INVALID_PARAMETER;
    return (int32_t)RegSetKeyValueW(HKEY_CURRENT_USER, k, v, kind, data, (DWORD)len);
}

int32_t cnh_reg_delete_value(const uint8_t *key, size_t key_len, const uint8_t *name, size_t name_len) {
    wchar_t k[512], v[256];
    if (!wide(key, key_len, k, 512) || !wide(name, name_len, v, 256)) return ERROR_INVALID_PARAMETER;
    return (int32_t)RegDeleteKeyValueW(HKEY_CURRENT_USER, k, v);
}

int32_t cnh_reg_create_key(const uint8_t *key, size_t key_len) {
    wchar_t k[512];
    HKEY opened;
    if (!wide(key, key_len, k, 512)) return ERROR_INVALID_PARAMETER;
    LSTATUS status = RegCreateKeyExW(HKEY_CURRENT_USER, k, 0, NULL, 0, KEY_WRITE, NULL, &opened, NULL);
    if (status == ERROR_SUCCESS) RegCloseKey(opened);
    return (int32_t)status;
}

bool cnh_reg_has_key(const uint8_t *key, size_t key_len) {
    wchar_t k[512];
    HKEY opened;
    if (!key_len || !wide(key, key_len, k, 512) || RegOpenKeyExW(HKEY_CURRENT_USER, k, 0, KEY_READ, &opened)) return false;
    RegCloseKey(opened);
    return true;
}

int32_t cnh_reg_delete_tree(const uint8_t *key, size_t key_len) {
    wchar_t k[512];
    if (!key_len || !wide(key, key_len, k, 512)) return ERROR_INVALID_PARAMETER;
    return (int32_t)RegDeleteTreeW(HKEY_CURRENT_USER, k);
}

size_t cnh_reg_subkey(const uint8_t *key, size_t key_len, uint32_t index, uint8_t *out, size_t cap) {
    wchar_t k[512], name[256];
    HKEY opened;
    DWORD len = 256;
    if (!wide(key, key_len, k, 512) || RegOpenKeyExW(HKEY_CURRENT_USER, k, 0, KEY_READ, &opened)) return 0;
    LSTATUS status = RegEnumKeyExW(opened, index, name, &len, NULL, NULL, NULL, NULL);
    RegCloseKey(opened);
    return status == ERROR_SUCCESS ? narrow(name, (int)len, out, cap) : 0;
}

uint32_t cnh_windows_build(void) {
    wchar_t build[16] = {0};
    DWORD size = sizeof build;
    if (RegGetValueW(HKEY_LOCAL_MACHINE, L"SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion", L"CurrentBuildNumber",
                     RRF_RT_REG_SZ, NULL, build, &size))
        return 0;
    return (uint32_t)wcstoul(build, NULL, 10);
}

// A string as REG_SZ stores it, terminator included; the returned size is in bytes.
size_t cnh_utf16(const uint8_t *text, size_t len, uint8_t *out, size_t cap) {
    if (cap < 2 || len >= cap) return 0;
    int n = len ? MultiByteToWideChar(CP_UTF8, 0, (const char *)text, (int)len, (wchar_t *)out, (int)(cap / 2 - 1)) : 0;
    ((wchar_t *)out)[n] = 0;
    return (size_t)(n + 1) * 2;
}

size_t cnh_utf8_of_utf16(const uint8_t *data, size_t len, uint8_t *out, size_t cap) {
    const wchar_t *text = (const wchar_t *)data;
    return narrow(text, (int)wcsnlen(text, len / 2), out, cap);
}
// Shell links carrying the AppUserModelID.
static const PROPERTYKEY app_id_key = {{0x9f4c2855, 0x9f79, 0x4b39, {0xa8, 0xd0, 0xe1, 0xd4, 0x2d, 0xe1, 0xd5, 0xf3}}, 5};

static bool com_join(void) { return SUCCEEDED(CoInitializeEx(NULL, COINIT_APARTMENTTHREADED)); }

static IShellLinkW *new_link(void) {
    IShellLinkW *link = NULL;
    return SUCCEEDED(CoCreateInstance(&CLSID_ShellLink, NULL, CLSCTX_INPROC_SERVER, &IID_IShellLinkW, (void **)&link)) ? link : NULL;
}

static HRESULT persist(IShellLinkW *link, const wchar_t *path, bool save) {
    IPersistFile *file = NULL;
    HRESULT hr = IShellLinkW_QueryInterface(link, &IID_IPersistFile, (void **)&file);
    if (FAILED(hr)) return hr;
    hr = save ? IPersistFile_Save(file, path, TRUE) : IPersistFile_Load(file, path, STGM_READ);
    IPersistFile_Release(file);
    return hr;
}

int32_t cnh_shortcut_create(const uint8_t *path, size_t path_len, const uint8_t *target, size_t target_len,
                            const uint8_t *app_id, size_t app_id_len, const uint8_t *description, size_t description_len,
                            const uint8_t *workdir, size_t workdir_len) {
    wchar_t at[UNITS], exe[UNITS], id[256], about[512], dir[UNITS];
    if (!wide(path, path_len, at, UNITS) || !wide(target, target_len, exe, UNITS) || !wide(app_id, app_id_len, id, 256) ||
        !wide(description, description_len, about, 512) || !wide(workdir, workdir_len, dir, UNITS))
        return E_INVALIDARG;
    bool joined = com_join();
    IShellLinkW *link = new_link();
    IPropertyStore *store = NULL;
    HRESULT hr = link ? S_OK : E_FAIL;
    if (SUCCEEDED(hr)) hr = IShellLinkW_SetPath(link, exe);
    if (SUCCEEDED(hr)) hr = IShellLinkW_SetWorkingDirectory(link, dir);
    if (SUCCEEDED(hr)) hr = IShellLinkW_SetIconLocation(link, exe, 0);
    if (SUCCEEDED(hr)) hr = IShellLinkW_SetDescription(link, about);
    if (SUCCEEDED(hr)) hr = IShellLinkW_QueryInterface(link, &IID_IPropertyStore, (void **)&store);
    if (SUCCEEDED(hr)) {
        // The store copies the string.
        PROPVARIANT value = {.vt = VT_LPWSTR, .pwszVal = id};
        hr = IPropertyStore_SetValue(store, &app_id_key, &value);
    }
    if (SUCCEEDED(hr)) hr = IPropertyStore_Commit(store);
    if (SUCCEEDED(hr)) hr = persist(link, at, true);
    if (store) IPropertyStore_Release(store);
    if (link) IShellLinkW_Release(link);
    if (joined) CoUninitialize();
    return (int32_t)hr;
}

// `what`: 0 the program the shortcut starts, 1 its AppUserModelID.
size_t cnh_shortcut_read(const uint8_t *path, size_t path_len, uint32_t what, uint8_t *out, size_t cap) {
    wchar_t at[UNITS], target[1024] = {0};
    if (!wide(path, path_len, at, UNITS)) return 0;
    DWORD attributes = GetFileAttributesW(at);
    if (attributes == INVALID_FILE_ATTRIBUTES || (attributes & FILE_ATTRIBUTE_DIRECTORY)) return 0;
    bool joined = com_join();
    IShellLinkW *link = new_link();
    size_t n = 0;
    if (link && SUCCEEDED(persist(link, at, false))) {
        if (!what) {
            if (SUCCEEDED(IShellLinkW_GetPath(link, target, 1024, NULL, 0))) n = narrow_z(target, out, cap);
        } else {
            IPropertyStore *store = NULL;
            PROPVARIANT value = {0};
            if (SUCCEEDED(IShellLinkW_QueryInterface(link, &IID_IPropertyStore, (void **)&store)) &&
                SUCCEEDED(IPropertyStore_GetValue(store, &app_id_key, &value)) && value.vt == VT_LPWSTR)
                n = narrow_z(value.pwszVal, out, cap);
            PropVariantClear(&value);
            if (store) IPropertyStore_Release(store);
        }
    }
    if (link) IShellLinkW_Release(link);
    if (joined) CoUninitialize();
    return n;
}

// Processes. A held handle keeps Windows from giving the id to another process.
size_t cnh_processes(uint32_t *pids, size_t pid_count, uint32_t *parents, size_t parent_count) {
    HANDLE snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
    if (snapshot == INVALID_HANDLE_VALUE) return 0;
    PROCESSENTRY32W entry = {.dwSize = sizeof entry};
    size_t n = 0, cap = pid_count < parent_count ? pid_count : parent_count;
    for (BOOL more = Process32FirstW(snapshot, &entry); more && n < cap; more = Process32NextW(snapshot, &entry)) {
        if (entry.th32ProcessID == GetCurrentProcessId()) continue;
        pids[n] = entry.th32ProcessID;
        parents[n++] = entry.th32ParentProcessID;
    }
    CloseHandle(snapshot);
    return n;
}

uint64_t cnh_process_query(uint32_t pid) {
    return (uint64_t)(uintptr_t)OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, pid);
}

// Opened only once the program matched: no other process is ever opened with the right to end it.
uint64_t cnh_process_control(uint32_t pid) {
    return (uint64_t)(uintptr_t)OpenProcess(SYNCHRONIZE | PROCESS_TERMINATE, FALSE, pid);
}

size_t cnh_process_image(uint64_t handle, uint8_t *out, size_t cap) {
    wchar_t image[1024];
    DWORD len = 1024;
    return QueryFullProcessImageNameW((HANDLE)(uintptr_t)handle, 0, image, &len) ? narrow(image, (int)len, out, cap) : 0;
}

uint64_t cnh_process_created(uint64_t handle) {
    FILETIME start, exit, kernel, user;
    if (!GetProcessTimes((HANDLE)(uintptr_t)handle, &start, &exit, &kernel, &user)) return 0;
    return (uint64_t)start.dwHighDateTime << 32 | start.dwLowDateTime;
}

bool cnh_process_wait(uint64_t handle, uint32_t ms) { return WaitForSingleObject((HANDLE)(uintptr_t)handle, ms) == WAIT_OBJECT_0; }
void cnh_process_terminate(uint64_t handle) { TerminateProcess((HANDLE)(uintptr_t)handle, 1); }
void cnh_process_close(uint64_t handle) {
    if (handle) CloseHandle((HANDLE)(uintptr_t)handle);
}

typedef struct {
    const uint32_t *pids;
    size_t count;
} Walk;

static BOOL CALLBACK close_one(HWND window, LPARAM arg) {
    const Walk *walk = (const Walk *)arg;
    DWORD pid = 0;
    GetWindowThreadProcessId(window, &pid);
    for (size_t i = 0; i < walk->count; i++)
        if (walk->pids[i] == pid && IsWindowVisible(window) && !GetWindow(window, GW_OWNER))
            PostMessageW(window, WM_CLOSE, 0, 0);
    return TRUE;
}

// Asks the top-level windows of `pids` to close, as their close button would.
void cnh_close_windows(const uint32_t *pids, size_t count) {
    Walk walk = {pids, count};
    EnumWindows(close_one, (LPARAM)&walk);
}

void cnh_attach_console(void) { AttachConsole(ATTACH_PARENT_PROCESS); }

// A yes/no question, or an error to acknowledge.
bool cnh_ask(const uint8_t *title, size_t title_len, const uint8_t *text, size_t text_len, bool question) {
    wchar_t caption[256], body[2048];
    if (!wide(title, title_len, caption, 256) || !wide(text, text_len, body, 2048)) return false;
    return MessageBoxW(NULL, body, caption, question ? MB_YESNO | MB_ICONQUESTION : MB_ICONERROR) == IDYES;
}

// The arguments of a command line, split as Windows does for the program, NUL-terminated each.
size_t cnh_split_arguments(const uint8_t *arguments, size_t len, uint8_t *out, size_t cap) {
    wchar_t line[8192] = L"launcher ";  // the program name follows other quoting rules
    int count = 0;
    if (!wide(arguments, len, line + 9, 8192 - 9)) return 0;
    wchar_t **words = CommandLineToArgvW(line, &count);
    if (!words) return 0;
    size_t used = 0;
    for (int i = 1; i < count && used < cap; i++) {
        used += narrow_z(words[i], out + used, cap - used);
        if (used < cap) out[used++] = 0;
    }
    LocalFree(words);
    return used;
}

// Deletes `root` once nothing holds it, trying for a minute and stopping as soon as it is gone, so
// a folder installed there afterwards stays. The path reaches `cmd.exe` through the environment,
// read with delayed expansion after the line is parsed: no folder name can run a command.
// `CREATE_NO_WINDOW` alone, or each `ping` would open a console window.
bool cnh_remove_after_exit(const uint8_t *root, size_t len) {
    wchar_t path[UNITS], system[MAX_PATH], exe[MAX_PATH + 16];
    if (!wide(root, len, path, UNITS) || !len || !GetSystemDirectoryW(system, MAX_PATH)) return false;
    swprintf(exe, MAX_PATH + 16, L"%ls\\cmd.exe", system);
    wchar_t line[] =
        L"cmd.exe /d /v:on /c for /l %i in (1,1,30) do @(rd /s /q \"!CODENOMAD_UNINSTALL_ROOT!\" 2>nul "
        L"& if not exist \"!CODENOMAD_UNINSTALL_ROOT!\" (exit) else (ping -n 3 127.0.0.1 >nul))";
    STARTUPINFOW startup = {.cb = sizeof startup};
    PROCESS_INFORMATION process;
    SetEnvironmentVariableW(L"CODENOMAD_UNINSTALL_ROOT", path);
    BOOL started = CreateProcessW(exe, line, NULL, NULL, FALSE, CREATE_NO_WINDOW, NULL, system, &startup, &process);
    SetEnvironmentVariableW(L"CODENOMAD_UNINSTALL_ROOT", NULL);
    if (!started) return false;
    CloseHandle(process.hThread);
    CloseHandle(process.hProcess);
    return true;
}

// One `Connection: close` request to 127.0.0.1; the response, 2 s per step.
size_t cnh_loopback_exchange(uint16_t port, const uint8_t *request, size_t len, uint8_t *out, size_t cap) {
    WSADATA data;
    if (WSAStartup(MAKEWORD(2, 2), &data)) return 0;
    size_t got = 0;
    SOCKET s = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
    if (s != INVALID_SOCKET) {
        DWORD timeout = 2000;
        setsockopt(s, SOL_SOCKET, SO_RCVTIMEO, (const char *)&timeout, sizeof timeout);
        setsockopt(s, SOL_SOCKET, SO_SNDTIMEO, (const char *)&timeout, sizeof timeout);
        struct sockaddr_in to = {.sin_family = AF_INET, .sin_port = htons(port), .sin_addr.s_addr = htonl(INADDR_LOOPBACK)};
        if (!connect(s, (struct sockaddr *)&to, sizeof to) && send(s, (const char *)request, (int)len, 0) == (int)len) {
            int n;
            while (got < cap && (n = recv(s, (char *)out + got, (int)(cap - got), 0)) > 0) got += (size_t)n;
        }
        closesocket(s);
    }
    WSACleanup();
    return got;
}

#else
size_t cnh_known_folder(uint32_t which, uint8_t *out, size_t cap) { return (void)which, (void)out, (void)cap, 0; }
size_t cnh_real_path(const uint8_t *path, size_t len, uint8_t *out, size_t cap) {
    return (void)path, (void)len, (void)out, (void)cap, 0;
}
bool cnh_is_link(const uint8_t *path, size_t len) { return (void)path, (void)len, false; }
int32_t cnh_reg_get(const uint8_t *key, size_t key_len, const uint8_t *name, size_t name_len, uint32_t *kind, uint8_t *out,
                    size_t cap, uint32_t *len) {
    (void)key, (void)key_len, (void)name, (void)name_len, (void)kind, (void)out, (void)cap, (void)len;
    return -1;
}
int32_t cnh_reg_set(const uint8_t *key, size_t key_len, const uint8_t *name, size_t name_len, uint32_t kind,
                    const uint8_t *data, size_t len) {
    (void)key, (void)key_len, (void)name, (void)name_len, (void)kind, (void)data, (void)len;
    return -1;
}
int32_t cnh_reg_delete_value(const uint8_t *key, size_t key_len, const uint8_t *name, size_t name_len) {
    return (void)key, (void)key_len, (void)name, (void)name_len, -1;
}
int32_t cnh_reg_create_key(const uint8_t *key, size_t key_len) { return (void)key, (void)key_len, -1; }
bool cnh_reg_has_key(const uint8_t *key, size_t key_len) { return (void)key, (void)key_len, false; }
int32_t cnh_reg_delete_tree(const uint8_t *key, size_t key_len) { return (void)key, (void)key_len, -1; }
size_t cnh_reg_subkey(const uint8_t *key, size_t key_len, uint32_t index, uint8_t *out, size_t cap) {
    return (void)key, (void)key_len, (void)index, (void)out, (void)cap, 0;
}
uint32_t cnh_windows_build(void) { return 0; }
size_t cnh_utf16(const uint8_t *text, size_t len, uint8_t *out, size_t cap) { return (void)text, (void)len, (void)out, (void)cap, 0; }
size_t cnh_utf8_of_utf16(const uint8_t *data, size_t len, uint8_t *out, size_t cap) {
    return (void)data, (void)len, (void)out, (void)cap, 0;
}
int32_t cnh_shortcut_create(const uint8_t *path, size_t path_len, const uint8_t *target, size_t target_len,
                            const uint8_t *app_id, size_t app_id_len, const uint8_t *description, size_t description_len,
                            const uint8_t *workdir, size_t workdir_len) {
    (void)path, (void)path_len, (void)target, (void)target_len, (void)app_id, (void)app_id_len;
    (void)description, (void)description_len, (void)workdir, (void)workdir_len;
    return -1;
}
size_t cnh_shortcut_read(const uint8_t *path, size_t path_len, uint32_t what, uint8_t *out, size_t cap) {
    return (void)path, (void)path_len, (void)what, (void)out, (void)cap, 0;
}
size_t cnh_processes(uint32_t *pids, size_t pid_count, uint32_t *parents, size_t parent_count) {
    return (void)pids, (void)pid_count, (void)parents, (void)parent_count, 0;
}
uint64_t cnh_process_query(uint32_t pid) { return (void)pid, 0; }
uint64_t cnh_process_control(uint32_t pid) { return (void)pid, 0; }
size_t cnh_process_image(uint64_t handle, uint8_t *out, size_t cap) { return (void)handle, (void)out, (void)cap, 0; }
uint64_t cnh_process_created(uint64_t handle) { return (void)handle, 0; }
bool cnh_process_wait(uint64_t handle, uint32_t ms) { return (void)handle, (void)ms, false; }
void cnh_process_terminate(uint64_t handle) { (void)handle; }
void cnh_process_close(uint64_t handle) { (void)handle; }
void cnh_close_windows(const uint32_t *pids, size_t count) { (void)pids, (void)count; }
void cnh_attach_console(void) {}
bool cnh_ask(const uint8_t *title, size_t title_len, const uint8_t *text, size_t text_len, bool question) {
    return (void)title, (void)title_len, (void)text, (void)text_len, (void)question, false;
}
size_t cnh_split_arguments(const uint8_t *arguments, size_t len, uint8_t *out, size_t cap) {
    return (void)arguments, (void)len, (void)out, (void)cap, 0;
}
bool cnh_remove_after_exit(const uint8_t *root, size_t len) { return (void)root, (void)len, false; }
size_t cnh_loopback_exchange(uint16_t port, const uint8_t *request, size_t len, uint8_t *out, size_t cap) {
    return (void)port, (void)request, (void)len, (void)out, (void)cap, 0;
}
#endif
