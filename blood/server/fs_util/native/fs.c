// What Blood's std does not give on every system: the physical spelling of a path
// (Windows 8.3 names and letter case included) and an owner-only directory.
// Paths are UTF-8 with a length. A negative result is minus the system error code.
#include <stddef.h>
#include <stdint.h>
#include <string.h>

#ifdef _WIN32
#include <windows.h>
#include <sddl.h>
#include <stdlib.h>

// A heap copy; long absolute drive paths get the verbatim prefix, as other runtimes do.
static wchar_t *cn_wide(const uint8_t *path, size_t len) {
    if (len == 0 || len > 32000 || memchr(path, 0, len)) return NULL;
    wchar_t *w = malloc((len + 16) * sizeof *w);
    if (!w) return NULL;
    int n = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, (const char *)path, (int)len, w, (int)len);
    if (n <= 0) { free(w); return NULL; }
    w[n] = 0;
    if (n >= 248 && w[1] == L':') {
        wchar_t *full = malloc(32800 * sizeof *full);
        if (!full) { free(w); return NULL; }
        memcpy(full, L"\\\\?\\", 4 * sizeof *full);
        DWORD m = GetFullPathNameW(w, 32768, full + 4, NULL);
        free(w);
        if (m == 0 || m >= 32768) { free(full); return NULL; }
        return full;
    }
    return w;
}

int64_t cn_realpath(const uint8_t *path, size_t len, uint8_t *out, size_t cap) {
    wchar_t *w = cn_wide(path, len);
    if (!w) return -ERROR_INVALID_NAME;
    HANDLE h = CreateFileW(w, 0, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, NULL, OPEN_EXISTING,
                           FILE_FLAG_BACKUP_SEMANTICS, NULL);
    DWORD error = h == INVALID_HANDLE_VALUE ? GetLastError() : 0;
    free(w);
    if (error) return -(int64_t)error;
    wchar_t *final = malloc(32768 * sizeof *final);
    if (!final) { CloseHandle(h); return -ERROR_NOT_ENOUGH_MEMORY; }
    DWORD n = GetFinalPathNameByHandleW(h, final, 32768, FILE_NAME_NORMALIZED | VOLUME_NAME_DOS);
    error = n == 0 || n >= 32768 ? GetLastError() : 0;
    CloseHandle(h);
    int m = 0;
    if (!error) {
        m = WideCharToMultiByte(CP_UTF8, WC_ERR_INVALID_CHARS, final, (int)n, (char *)out, (int)cap, NULL, NULL);
        if (m <= 0) error = GetLastError();
    }
    free(final);
    return error ? -(int64_t)error : m;
}

// Protected DACL: owner and SYSTEM only, inherited by children. Refuses a reparse point.
int32_t cn_private_dir(const uint8_t *path, size_t len) {
    wchar_t *w = cn_wide(path, len);
    if (!w) return -ERROR_INVALID_NAME;
    int32_t result = 0;
    DWORD attributes = GetFileAttributesW(w);
    PSECURITY_DESCRIPTOR descriptor = NULL;
    if (attributes == INVALID_FILE_ATTRIBUTES) result = -(int32_t)GetLastError();
    else if (attributes & FILE_ATTRIBUTE_REPARSE_POINT) result = -ERROR_REPARSE_POINT_ENCOUNTERED;
    else if (!ConvertStringSecurityDescriptorToSecurityDescriptorW(L"D:P(A;OICI;FA;;;OW)(A;OICI;FA;;;SY)",
                                                                   SDDL_REVISION_1, &descriptor, NULL) ||
             !SetFileSecurityW(w, DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION, descriptor))
        result = -(int32_t)GetLastError();
    if (descriptor) LocalFree(descriptor);
    free(w);
    return result;
}
// The 64-bit file index of the entry itself, which on ReFS packs both halves of its 128-bit ID. 0 on failure.
uint64_t cn_file_index(const uint8_t *path, size_t len) {
    wchar_t *w = cn_wide(path, len);
    if (!w) return 0;
    HANDLE h = CreateFileW(w, FILE_READ_ATTRIBUTES, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, NULL,
                           OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT, NULL);
    free(w);
    if (h == INVALID_HANDLE_VALUE) return 0;
    BY_HANDLE_FILE_INFORMATION info;
    BOOL ok = GetFileInformationByHandle(h, &info);
    CloseHandle(h);
    return ok ? (uint64_t)info.nFileIndexHigh << 32 | info.nFileIndexLow : 0;
}
// Whether the entry itself is a directory, so a dangling directory link is told apart.
int32_t cn_directory_entry(const uint8_t *path, size_t len) {
    wchar_t *w = cn_wide(path, len);
    if (!w) return 0;
    DWORD attributes = GetFileAttributesW(w);
    free(w);
    return attributes != INVALID_FILE_ATTRIBUTES && (attributes & FILE_ATTRIBUTE_DIRECTORY) != 0;
}
#else
#include <errno.h>
#include <limits.h>
#include <stdlib.h>
#include <sys/stat.h>

static int cn_copy(char *to, size_t cap, const uint8_t *path, size_t len) {
    if (len == 0 || len >= cap || memchr(path, 0, len)) return 0;
    memcpy(to, path, len);
    to[len] = 0;
    return 1;
}

int64_t cn_realpath(const uint8_t *path, size_t len, uint8_t *out, size_t cap) {
    char in[PATH_MAX + 1], real[PATH_MAX + 1];
    if (!cn_copy(in, sizeof in, path, len)) return -ENOENT;
    if (!realpath(in, real)) return -errno;
    size_t n = strlen(real);
    if (n > cap) return -ENAMETOOLONG;
    memcpy(out, real, n);
    return (int64_t)n;
}

int32_t cn_private_dir(const uint8_t *path, size_t len) {
    char in[PATH_MAX + 1];
    if (!cn_copy(in, sizeof in, path, len)) return -ENOENT;
    return chmod(in, 0700) ? -errno : 0;
}

uint64_t cn_file_index(const uint8_t *path, size_t len) {
    char in[PATH_MAX + 1];
    struct stat s;
    return cn_copy(in, sizeof in, path, len) && lstat(in, &s) == 0 ? (uint64_t)s.st_ino : 0;
}

// A POSIX link never carries a directory kind of its own.
int32_t cn_directory_entry(const uint8_t *path, size_t len) {
    (void)path;
    (void)len;
    return 0;
}
#endif
