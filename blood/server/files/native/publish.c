// Publishing a staged file over a project file without losing what the old one carried
// (Windows DACL and named streams, POSIX owner and mode). Paths are UTF-8 with a length;
// a negative result is minus the system error code.
#include <stddef.h>
#include <stdint.h>
#include <string.h>

#ifdef _WIN32
#include <windows.h>
#include <aclapi.h>
#include <stdlib.h>

static wchar_t *cn_path(const uint8_t *path, size_t len) {
    if (len == 0 || len > 32000 || memchr(path, 0, len)) return NULL;
    wchar_t *w = malloc((len + 8) * sizeof *w);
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

int32_t cn_replace_file(const uint8_t *target, size_t target_len, const uint8_t *staged, size_t staged_len,
                        const uint8_t *backup, size_t backup_len) {
    wchar_t *to = cn_path(target, target_len), *from = cn_path(staged, staged_len), *old = cn_path(backup, backup_len);
    int32_t result = -ERROR_INVALID_NAME;
    if (to && from && old) result = ReplaceFileW(to, from, old, 0, NULL, NULL) ? 0 : -(int32_t)GetLastError();
    free(to);
    free(from);
    free(old);
    return result;
}

// Moves a new file into place, never over an existing name, then gives it the folder's permissions.
int32_t cn_publish_new(const uint8_t *staged, size_t staged_len, const uint8_t *target, size_t target_len) {
    wchar_t *from = cn_path(staged, staged_len), *to = cn_path(target, target_len);
    int32_t result = -ERROR_INVALID_NAME;
    if (from && to) {
        result = MoveFileExW(from, to, 0) ? 0 : -(int32_t)GetLastError();
        if (result == 0) {
            ACL empty;
            // An unprotected empty list leaves only what the folder gives. FAT has no lists.
            if (InitializeAcl(&empty, sizeof empty, ACL_REVISION))
                SetNamedSecurityInfoW(to, SE_FILE_OBJECT, DACL_SECURITY_INFORMATION | UNPROTECTED_DACL_SECURITY_INFORMATION,
                                      NULL, NULL, &empty, NULL);
        }
    }
    free(from);
    free(to);
    return result;
}

int32_t cn_keep_owner(const uint8_t *original, size_t original_len, const uint8_t *staged, size_t staged_len) {
    (void)original; (void)original_len; (void)staged; (void)staged_len;
    return 0;
}
#else
#include <errno.h>
#include <limits.h>
#include <stdio.h>
#include <sys/stat.h>
#include <unistd.h>

static int cn_copy_path(char *to, const uint8_t *path, size_t len) {
    if (len == 0 || len > PATH_MAX || memchr(path, 0, len)) return 0;
    memcpy(to, path, len);
    to[len] = 0;
    return 1;
}

int32_t cn_replace_file(const uint8_t *target, size_t target_len, const uint8_t *staged, size_t staged_len,
                        const uint8_t *backup, size_t backup_len) {
    char to[PATH_MAX + 1], from[PATH_MAX + 1];
    (void)backup; (void)backup_len;
    if (!cn_copy_path(to, target, target_len) || !cn_copy_path(from, staged, staged_len)) return -ENOENT;
    return rename(from, to) ? -errno : 0;
}

int32_t cn_publish_new(const uint8_t *staged, size_t staged_len, const uint8_t *target, size_t target_len) {
    char from[PATH_MAX + 1], to[PATH_MAX + 1];
    if (!cn_copy_path(from, staged, staged_len) || !cn_copy_path(to, target, target_len)) return -ENOENT;
    if (link(from, to)) return -errno;
    unlink(from);
    return 0;
}

// The staged file takes the owner and the mode a normal write of the original would keep.
int32_t cn_keep_owner(const uint8_t *original, size_t original_len, const uint8_t *staged, size_t staged_len) {
    char old[PATH_MAX + 1], new_path[PATH_MAX + 1];
    struct stat source, temporary;
    if (!cn_copy_path(old, original, original_len) || !cn_copy_path(new_path, staged, staged_len)) return -ENOENT;
    if (lstat(old, &source) || lstat(new_path, &temporary)) return -errno;
    if ((source.st_uid != temporary.st_uid || source.st_gid != temporary.st_gid) &&
        lchown(new_path, source.st_uid, source.st_gid))
        return -errno;
    return chmod(new_path, source.st_mode & 01777) ? -errno : 0;
}
#endif
