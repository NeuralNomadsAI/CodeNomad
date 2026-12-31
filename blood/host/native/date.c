// Local civil time, and Windows' ICU for localized dates (../date.blood).
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

#ifdef _WIN32
#include <windows.h>
#include <icu.h>

bool cnh_local_clock(int64_t seconds, int32_t *out, size_t cap) {
    if (cap < 6 || seconds < -11644473600 || seconds > 253402300799) return false;
    ULARGE_INTEGER ticks = {.QuadPart = (uint64_t)(seconds + 11644473600) * 10000000};
    FILETIME file = {ticks.LowPart, ticks.HighPart};
    SYSTEMTIME utc, local;
    // A null zone selects the user's current one.
    if (!FileTimeToSystemTime(&file, &utc) || !SystemTimeToTzSpecificLocalTimeEx(NULL, &utc, &local)) return false;
    int32_t parts[6] = {local.wYear, local.wMonth, local.wDay, local.wHour, local.wMinute, local.wSecond};
    memcpy(out, parts, sizeof parts);
    return true;
}

int64_t cnh_utc_offset(int64_t seconds) { return (void)seconds, 0; }

// Windows 10 1903 ships ICU in System32; resolved at run time.
#define ICU(F) F(udatpg_open) F(udatpg_getBestPattern) F(udatpg_close) F(udat_open) F(udat_format) F(udat_close) \
    F(ucal_getDefaultTimeZone) F(ucal_openTimeZones) F(uenum_unext) F(uenum_close)
#define DECLARE(name) static __typeof__(&name) p_##name;
ICU(DECLARE)

static BOOL CALLBACK load(PINIT_ONCE once, PVOID arg, PVOID *context) {
    (void)once, (void)arg, (void)context;
    HMODULE module = LoadLibraryExW(L"icu.dll", NULL, LOAD_LIBRARY_SEARCH_SYSTEM32);
    if (!module) return FALSE;
#define RESOLVE(name) \
    if (!(p_##name = (__typeof__(p_##name))(void *)GetProcAddress(module, #name))) return FALSE;
    ICU(RESOLVE)
    return TRUE;
}

static bool icu(void) {
    static INIT_ONCE once = INIT_ONCE_STATIC_INIT;
    return InitOnceExecuteOnce(&once, load, NULL, NULL);
}

static size_t utf8(const UChar *text, int32_t len, uint8_t *out, size_t cap) {
    return len > 0 ? (size_t)WideCharToMultiByte(CP_UTF8, 0, (const wchar_t *)text, len, (char *)out, (int)cap, NULL, NULL) : 0;
}

size_t cnh_icu_zone(uint8_t *out, size_t cap) {
    if (!icu()) return 0;
    UChar zone[128];
    UErrorCode status = U_ZERO_ERROR;
    int32_t len = p_ucal_getDefaultTimeZone(zone, 128, &status);
    return U_SUCCESS(status) && len < 128 ? utf8(zone, len, out, cap) : 0;
}

// The system zone matching `name` whatever its case: an unknown name would silently mean UTC.
static int32_t system_zone(const UChar *name, UChar out[128]) {
    UErrorCode status = U_ZERO_ERROR;
    UEnumeration *zones = p_ucal_openTimeZones(&status);
    if (U_FAILURE(status) || !zones) return 0;
    int32_t found = 0, len = 0;
    const UChar *zone;
    while (!found && (zone = p_uenum_unext(zones, &len, &status)) && U_SUCCESS(status)) {
        if (len < 128 && !_wcsicmp((const wchar_t *)zone, (const wchar_t *)name)) {
            memcpy(out, zone, (size_t)len * sizeof *out);
            found = len;
        }
    }
    p_uenum_close(zones);
    return found;
}

static int32_t format(UDateFormat *date, double millis, UChar out[128]) {
    UErrorCode status = U_ZERO_ERROR;
    int32_t len = p_udat_format(date, millis, out, 128, NULL, &status);
    p_udat_close(date);
    return U_SUCCESS(status) && len < 128 ? len : 0;
}

// kind 0: numeric date and time with seconds; 1: medium date, short time; 2: medium date; 3: month and day.
size_t cnh_icu_format(uint32_t kind, uint64_t millis, const uint8_t *locale, size_t locale_len, const uint8_t *zone,
                      size_t zone_len, uint8_t *out, size_t cap) {
    char tag[64];
    if (!icu() || locale_len >= sizeof tag) return 0;
    memcpy(tag, locale, locale_len);
    tag[locale_len] = 0;
    UChar name[128] = {0}, id[128], text[128], pattern[128];
    int32_t id_len = 0;
    int n = zone_len ? MultiByteToWideChar(CP_UTF8, 0, (const char *)zone, (int)zone_len, (wchar_t *)name, 127) : 0;
    // "UTC", "GMT" and "GMT+hh:mm" are ICU's own; anything else must be a zone the system lists.
    if (n >= 3 && (!wcsncmp((const wchar_t *)name, L"GMT", 3) || !wcscmp((const wchar_t *)name, L"UTC"))) {
        memcpy(id, name, sizeof name);
        id_len = n;
    } else if (n) {
        id_len = system_zone(name, id);
    }
    UErrorCode status = U_ZERO_ERROR;
    if (kind == 0 || kind == 3) {
        const UChar *skeleton = kind == 0 ? u"yMdjms" : u"MMMd";
        UDateTimePatternGenerator *generator = p_udatpg_open(tag, &status);
        if (U_FAILURE(status) || !generator) return 0;
        int32_t len = p_udatpg_getBestPattern(generator, skeleton, -1, pattern, 128, &status);
        p_udatpg_close(generator);
        if (U_FAILURE(status) || len <= 0 || len >= 128) return 0;
        UDateFormat *date = p_udat_open(UDAT_PATTERN, UDAT_PATTERN, tag, id_len ? id : NULL, id_len, pattern, len, &status);
        return date && U_SUCCESS(status) ? utf8(text, format(date, (double)millis, text), out, cap) : 0;
    }
    UDateFormatStyle time = kind == 1 ? UDAT_SHORT : UDAT_NONE;
    UDateFormat *date = p_udat_open(time, UDAT_MEDIUM, tag, id_len ? id : NULL, id_len, NULL, 0, &status);
    int32_t len = date && U_SUCCESS(status) ? format(date, (double)millis, text) : 0;
    if (!len && id_len) {
        status = U_ZERO_ERROR;
        date = p_udat_open(time, UDAT_MEDIUM, tag, NULL, 0, NULL, 0, &status);
        len = date && U_SUCCESS(status) ? format(date, (double)millis, text) : 0;
    }
    return utf8(text, len, out, cap);
}

#else
#include <time.h>

bool cnh_local_clock(int64_t seconds, int32_t *out, size_t cap) {
    time_t at = (time_t)seconds;
    struct tm local;
    if (cap < 6 || (int64_t)at != seconds || !localtime_r(&at, &local)) return false;
    int32_t parts[6] = {local.tm_year + 1900, local.tm_mon + 1, local.tm_mday, local.tm_hour, local.tm_min,
                        local.tm_sec > 59 ? 59 : local.tm_sec};
    memcpy(out, parts, sizeof parts);
    return true;
}

int64_t cnh_utc_offset(int64_t seconds) {
    time_t at = (time_t)seconds;
    struct tm local;
    return localtime_r(&at, &local) ? local.tm_gmtoff : 0;
}

size_t cnh_icu_zone(uint8_t *out, size_t cap) { return (void)out, (void)cap, 0; }

size_t cnh_icu_format(uint32_t kind, uint64_t millis, const uint8_t *locale, size_t locale_len, const uint8_t *zone,
                      size_t zone_len, uint8_t *out, size_t cap) {
    (void)kind, (void)millis, (void)locale, (void)locale_len, (void)zone, (void)zone_len, (void)out, (void)cap;
    return 0;
}
#endif
