// The desktop's appearance (../look.blood): bit 0 dark, bit 1 increased contrast, then the two letters of its language.
#include <stdint.h>

// `fr-FR`, `fr_FR.UTF-8` or `fr`; a language of three letters, `C` and `POSIX` are 0.
static uint32_t language(const char *tag) {
    uint32_t a = tag[0] | 32u, b = a == 32u ? 0 : tag[1] | 32u;
    if (a < 'a' || a > 'z' || b < 'a' || b > 'z' || (tag[2] && tag[2] != '-' && tag[2] != '_')) return 0;
    return a << 8 | b << 16;
}

#ifdef _WIN32
#include <windows.h>

uint32_t cnh_look(void) {
    DWORD light = 0, size = sizeof light;
    uint32_t look = 0;
    // Without the value, Windows draws its apps light.
    if (RegGetValueW(HKEY_CURRENT_USER, L"Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize",
                     L"AppsUseLightTheme", RRF_RT_REG_DWORD, NULL, &light, &size) == ERROR_SUCCESS && !light)
        look |= 1;
    HIGHCONTRASTW contrast = {.cbSize = sizeof contrast};
    if (SystemParametersInfoW(SPI_GETHIGHCONTRAST, sizeof contrast, &contrast, 0) && (contrast.dwFlags & HCF_HIGHCONTRASTON))
        look |= 2;
    wchar_t wide[LOCALE_NAME_MAX_LENGTH];
    char tag[4] = {0};
    if (LCIDToLocaleName(GetUserDefaultUILanguage(), wide, LOCALE_NAME_MAX_LENGTH, 0))
        for (int i = 0; i < 3; i++) tag[i] = (char)wide[i];
    return look | language(tag);
}
#elif defined(__APPLE__)
#include <CoreFoundation/CoreFoundation.h>

static CFPropertyListRef preference(CFStringRef key, CFStringRef app) {
    CFPreferencesAppSynchronize(app);
    return CFPreferencesCopyAppValue(key, app);
}

uint32_t cnh_look(void) {
    uint32_t look = 0;
    CFPropertyListRef style = preference(CFSTR("AppleInterfaceStyle"), kCFPreferencesAnyApplication);
    if (style) {
        if (CFEqual(style, CFSTR("Dark"))) look |= 1;
        CFRelease(style);
    }
    CFPropertyListRef contrast = preference(CFSTR("increaseContrast"), CFSTR("com.apple.universalaccess"));
    if (contrast) {
        if (CFEqual(contrast, kCFBooleanTrue)) look |= 2;
        CFRelease(contrast);
    }
    CFArrayRef languages = CFLocaleCopyPreferredLanguages();
    char tag[32];
    if (languages) {
        if (CFArrayGetCount(languages) && CFStringGetCString(CFArrayGetValueAtIndex(languages, 0), tag, sizeof tag, kCFStringEncodingUTF8))
            look |= language(tag);
        CFRelease(languages);
    }
    return look;
}
#else
// Linux desktops only tell through a portal or a settings command: dark, normal contrast.
#include <stdlib.h>

uint32_t cnh_look(void) {
    static const char *const names[] = {"LC_ALL", "LC_MESSAGES", "LANG"};
    for (int i = 0; i < 3; i++) {
        const char *tag = getenv(names[i]);
        if (tag && *tag) return 1 | language(tag);
    }
    return 1;
}
#endif
