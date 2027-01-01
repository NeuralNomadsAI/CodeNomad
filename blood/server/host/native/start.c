// The environment a server starts its children with, and the PATH new programs get.
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <stdio.h>

#ifdef _WIN32
#include <windows.h>

static wchar_t *wide(const uint8_t *text, uint64_t len) {
    int n = MultiByteToWideChar(CP_UTF8, 0, (const char *)text, (int)len, NULL, 0);
    wchar_t *out = calloc((size_t)n + 1, sizeof *out);
    if (out && n) MultiByteToWideChar(CP_UTF8, 0, (const char *)text, (int)len, out, n);
    return out;
}

// An empty value removes the variable. Only before any other thread starts.
int32_t cn_set_env(const uint8_t *name, uint64_t name_len, const uint8_t *value, uint64_t value_len) {
    wchar_t *n = wide(name, name_len), *v = wide(value, value_len);
    BOOL ok = n && v && SetEnvironmentVariableW(n, value_len ? v : NULL);
    free(n);
    free(v);
    return ok != 0;
}

// The PATH of the machine, or of the user, as set now; its length in UTF-8, 0 without one.
int64_t cn_saved_path(int32_t machine, uint8_t *out, uint64_t len) {
    static wchar_t text[32768];
    DWORD size = sizeof text;
    LSTATUS got = RegGetValueW(machine ? HKEY_LOCAL_MACHINE : HKEY_CURRENT_USER,
        machine ? L"SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Environment" : L"Environment",
        L"Path", RRF_RT_REG_SZ, NULL, text, &size);
    if (got != ERROR_SUCCESS) return 0;
    int n = WideCharToMultiByte(CP_UTF8, 0, text, -1, (char *)out, (int)len, NULL, NULL);
    return n > 0 ? n - 1 : 0;
}

static DWORD registry(const wchar_t *field, DWORD kind, void *out, DWORD size) {
    return RegGetValueW(HKEY_LOCAL_MACHINE, L"SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion", field, kind, NULL, out, &size) == ERROR_SUCCESS;
}

// Product, installation type and version, one per line; its length in UTF-8, 0 when unknown.
int64_t cn_os_facts(uint8_t *out, uint64_t len) {
    wchar_t product[256] = L"", type[64] = L"", build[32] = L"", text[512];
    DWORD major, minor;
    if (!registry(L"CurrentMajorVersionNumber", RRF_RT_REG_DWORD, &major, sizeof major)
        || !registry(L"CurrentMinorVersionNumber", RRF_RT_REG_DWORD, &minor, sizeof minor)
        || !registry(L"CurrentBuildNumber", RRF_RT_REG_SZ, build, sizeof build)) return 0;
    if (!registry(L"ProductName", RRF_RT_REG_SZ, product, sizeof product)) product[0] = 0;
    if (!registry(L"InstallationType", RRF_RT_REG_SZ, type, sizeof type)) type[0] = 0;
    if (_snwprintf_s(text, 512, _TRUNCATE, L"%ls\n%ls\n%lu.%lu.%ls", product, type, major, minor, build) < 0) return 0;
    int n = WideCharToMultiByte(CP_UTF8, 0, text, -1, (char *)out, (int)len, NULL, NULL);
    return n > 0 ? n - 1 : 0;
}

// 40 is PF_AVX2_INSTRUCTIONS_AVAILABLE.
int32_t cn_avx2(void) { return IsProcessorFeaturePresent(40) != 0; }
#else
#include <sys/utsname.h>

int32_t cn_avx2(void) {
#if defined(__x86_64__)
    return __builtin_cpu_supports("avx2") != 0;
#else
    return 0;
#endif
}

// The kernel's release.
int64_t cn_os_facts(uint8_t *out, uint64_t len) {
    struct utsname system;
    if (uname(&system) < 0) return 0;
    size_t n = strlen(system.release);
    if (n > len) return 0;
    memcpy(out, system.release, n);
    return (int64_t)n;
}

int32_t cn_set_env(const uint8_t *name, uint64_t name_len, const uint8_t *value, uint64_t value_len) {
    char *n = calloc(name_len + 1, 1), *v = calloc(value_len + 1, 1);
    int bad = !n || !v;
    if (!bad) {
        memcpy(n, name, name_len);
        memcpy(v, value, value_len);
        bad = value_len ? setenv(n, v, 1) : unsetenv(n);
    }
    free(n);
    free(v);
    return !bad;
}

int64_t cn_saved_path(int32_t machine, uint8_t *out, uint64_t len) {
    (void)machine; (void)out; (void)len;
    return 0;
}
#endif
