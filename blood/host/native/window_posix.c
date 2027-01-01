// Not ported outside Windows yet: every call says it did nothing.
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

bool cnh_window_raise(const uint8_t *title, size_t len) { return (void)title, (void)len, false; }

bool cnh_window_frame(uint64_t window, const int32_t *rects, size_t n) { return (void)window, (void)rects, (void)n, false; }

bool cnh_window_command(uint64_t window, uint32_t command) { return (void)window, (void)command, false; }

bool cnh_window_maximized(uint64_t window) { return (void)window, false; }

bool cnh_window_badge(const uint8_t *title, size_t len, uint32_t count, const uint8_t *label, size_t label_len) {
    return (void)title, (void)len, (void)count, (void)label, (void)label_len, false;
}
