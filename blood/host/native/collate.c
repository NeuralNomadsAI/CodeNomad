// The system language's order of two names (../collate.blood).
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#ifdef _WIN32
#include <windows.h>

int32_t cnh_collate(const uint8_t *a, size_t a_len, const uint8_t *b, size_t b_len) {
    wchar_t x[512], y[512];
    int n = a_len ? MultiByteToWideChar(CP_UTF8, 0, (const char *)a, (int)a_len, x, 512) : 0;
    int m = b_len ? MultiByteToWideChar(CP_UTF8, 0, (const char *)b, (int)b_len, y, 512) : 0;
    // Punctuation counts as in Unicode's order, not Windows' word sort.
    int got = CompareStringEx(LOCALE_NAME_USER_DEFAULT, SORT_STRINGSORT, x, n, y, m, NULL, NULL, 0);
    return got ? got - CSTR_EQUAL : 0;
}
#elif defined(__linux__)
// ICU, as the Rust application: glibc's own order ignores punctuation.
#include <pthread.h>
#include <stdio.h>
#include <unicode/ucol.h>

static UCollator *language;

static void open_language(void) {
    const char *name = getenv("LC_ALL");
    if (!name || !*name) name = getenv("LC_COLLATE");
    if (!name || !*name) name = getenv("LANG");
    char locale[64] = {0};
    if (name) snprintf(locale, sizeof locale, "%.*s", (int)strcspn(name, ".@"), name);
    // An unconfigured system takes Unicode's root order.
    if (!strcmp(locale, "C") || !strcmp(locale, "POSIX")) locale[0] = 0;
    UErrorCode status = U_ZERO_ERROR;
    language = ucol_open(locale, &status);
}

int32_t cnh_collate(const uint8_t *a, size_t a_len, const uint8_t *b, size_t b_len) {
    static pthread_once_t once = PTHREAD_ONCE_INIT;
    pthread_once(&once, open_language);
    if (!language) return 0;
    UErrorCode status = U_ZERO_ERROR;
    int got = ucol_strcollUTF8(language, (const char *)a, (int32_t)a_len, (const char *)b, (int32_t)b_len, &status);
    return U_SUCCESS(status) ? got : 0;
}
#else
#include <locale.h>
#include <xlocale.h>

int32_t cnh_collate(const uint8_t *a, size_t a_len, const uint8_t *b, size_t b_len) {
    static _Atomic(locale_t) language;
    locale_t use = language;
    if (!use) language = use = newlocale(LC_COLLATE_MASK | LC_CTYPE_MASK, "", (locale_t)0);
    char x[1024] = {0}, y[1024] = {0};
    memcpy(x, a, a_len < sizeof x - 1 ? a_len : sizeof x - 1);
    memcpy(y, b, b_len < sizeof y - 1 ? b_len : sizeof y - 1);
    int got = use ? strcoll_l(x, y, use) : strcmp(x, y);
    return (got > 0) - (got < 0);
}
#endif
