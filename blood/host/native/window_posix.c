// Not ported outside Windows yet: every call says it did nothing.
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>

// `ui` cannot be told which display to use and prefers Wayland, where GNOME draws no title bar and a
// page has no parent window.
void cnh_window_prefer_x11(void) {
    const char *x = getenv("DISPLAY");
    if (x && x[0]) unsetenv("WAYLAND_DISPLAY");
}

uint32_t cnh_window_digit_row(void) { return 0; }

uint32_t cnh_layout_digit_row(const uint8_t *id, size_t len) { return (void)id, (void)len, 0; }

uint32_t cnh_window_bracket_keys(void) { return 0; }

uint32_t cnh_layout_bracket_keys(const uint8_t *id, size_t len) { return (void)id, (void)len, 0; }

bool cnh_window_raise(const uint8_t *title, size_t len) { return (void)title, (void)len, false; }

bool cnh_window_frame(uint64_t window, const int32_t *rects, size_t n) { return (void)window, (void)rects, (void)n, false; }

bool cnh_window_command(uint64_t window, uint32_t command) { return (void)window, (void)command, false; }

bool cnh_window_maximized(uint64_t window) { return (void)window, false; }

uint64_t cnh_window_pointed(int32_t *at, size_t n) { return (void)at, (void)n, 0; }

bool cnh_window_badge(const uint8_t *title, size_t len, uint32_t count, const uint8_t *label, size_t label_len) {
    return (void)title, (void)len, (void)count, (void)label, (void)label_len, false;
}
