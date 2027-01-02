// The OS protection of bridge tokens: Windows DPAPI and the macOS login Keychain. Returns the length
// written to `out`, or the negated platform error. Nothing else protects anything.
// For `memset_s` on macOS.
#define __STDC_WANT_LIB_EXT1__ 1
#include <stddef.h>
#include <stdint.h>
#include <string.h>

#ifdef _WIN32
#include <windows.h>
#include <wincrypt.h>
#endif
#ifdef __APPLE__
#include <Security/Security.h>
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
#endif

int64_t cn_dpapi(int32_t open, const uint8_t *in, size_t in_len, const uint8_t *entropy, size_t entropy_len,
                 uint8_t *out, size_t cap) {
#ifdef _WIN32
    DATA_BLOB src = {(DWORD)in_len, (BYTE *)in}, salt = {(DWORD)entropy_len, (BYTE *)entropy}, dst = {0, NULL};
    BOOL ok = open ? CryptUnprotectData(&src, NULL, &salt, NULL, NULL, CRYPTPROTECT_UI_FORBIDDEN, &dst)
                   : CryptProtectData(&src, NULL, &salt, NULL, NULL, CRYPTPROTECT_UI_FORBIDDEN, &dst);
    if (!ok) return -(int64_t)(uint32_t)GetLastError();
    int64_t n = dst.cbData <= cap ? (int64_t)dst.cbData : -(int64_t)ERROR_INSUFFICIENT_BUFFER;
    if (n >= 0) memcpy(out, dst.pbData, dst.cbData);
    if (open) SecureZeroMemory(dst.pbData, dst.cbData);
    LocalFree(dst.pbData);
    return n;
#else
    (void)open, (void)in, (void)in_len, (void)entropy, (void)entropy_len, (void)out, (void)cap;
    return -1;
#endif
}

// `op`: 0 adds, 1 reads, 2 deletes. A missing item is deleted already.
int64_t cn_keychain(int32_t op, const uint8_t *service, size_t service_len, const uint8_t *account,
                    size_t account_len, const uint8_t *in, size_t in_len, uint8_t *out, size_t cap) {
#ifdef __APPLE__
    OSStatus status;
    if (op == 0) {
        status = SecKeychainAddGenericPassword(NULL, (UInt32)service_len, (const char *)service, (UInt32)account_len,
                                               (const char *)account, (UInt32)in_len, in, NULL);
        return status == errSecSuccess ? 0 : status;
    }
    UInt32 length = 0;
    void *data = NULL;
    SecKeychainItemRef item = NULL;
    status = SecKeychainFindGenericPassword(NULL, (UInt32)service_len, (const char *)service, (UInt32)account_len,
                                            (const char *)account, op == 1 ? &length : NULL, op == 1 ? &data : NULL,
                                            &item);
    if (op == 2 && status == errSecItemNotFound) return 0;
    if (status != errSecSuccess) return status;
    int64_t n = 0;
    if (op == 1) {
        n = length <= cap ? (int64_t)length : errSecBufferTooSmall;
        if (n >= 0) memcpy(out, data, length);
        memset_s(data, length, 0, length);
        SecKeychainItemFreeContent(NULL, data);
    } else {
        status = SecKeychainItemDelete(item);
        if (status != errSecSuccess) n = status;
    }
    CFRelease(item);
    return n;
#else
    (void)op, (void)service, (void)service_len, (void)account, (void)account_len;
    (void)in, (void)in_len, (void)out, (void)cap;
    return -1;
#endif
}
