// Makes an existing folder its owner's alone. Apart from native.c: <windows.h> and AWS-LC share names.
#define _POSIX_C_SOURCE 200809L
#include <limits.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#include <windows.h>

#include <sddl.h>

// Access for the owner and SYSTEM only, and not the parent's. Files made here inherit it: the mode
// given to `AtomicFile.create` changes nothing on Windows.
bool cn_tls_private_dir(const uint8_t *path, size_t len) {
    wchar_t wide[MAX_PATH + 1];
    if (len == 0 || len > INT_MAX || memchr(path, 0, len)) return false;
    int n = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, (const char *)path, (int)len, wide, MAX_PATH);
    if (n <= 0) return false;
    wide[n] = 0;
    DWORD kind = GetFileAttributesW(wide);
    if (kind == INVALID_FILE_ATTRIBUTES || kind & FILE_ATTRIBUTE_REPARSE_POINT) return false;
    PSECURITY_DESCRIPTOR rule = NULL;
    bool ok = ConvertStringSecurityDescriptorToSecurityDescriptorW(L"D:P(A;OICI;FA;;;OW)(A;OICI;FA;;;SY)",
                                                                   SDDL_REVISION_1, &rule, NULL) &&
              SetFileSecurityW(wide, DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION, rule);
    LocalFree(rule);
    return ok;
}
#else
#include <sys/stat.h>

bool cn_tls_private_dir(const uint8_t *path, size_t len) {
    char name[PATH_MAX];
    if (len == 0 || len >= sizeof name || memchr(path, 0, len)) return false;
    memcpy(name, path, len);
    name[len] = 0;
    return chmod(name, 0700) == 0;
}
#endif
