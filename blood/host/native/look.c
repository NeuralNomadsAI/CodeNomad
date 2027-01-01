// The desktop's appearance (../look.blood): bit 0 dark, bit 1 increased contrast.
#include <stdint.h>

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
    return look;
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
    return look;
}
#else
// Linux desktops only tell through a portal or a settings command: dark, normal contrast.
uint32_t cnh_look(void) { return 1; }
#endif
