// Wayland tells no application where its windows stand, and X11 is not ported: only the size comes back.
#include <stddef.h>
#include <stdint.h>

uint32_t cw_place_read(uint64_t host, int32_t *out, size_t n) { return (void)host, (void)out, (void)n, 0; }

uint32_t cw_place(uint64_t host, int32_t x, int32_t y, int32_t width, int32_t height, uint32_t maximized) {
    return (void)host, (void)x, (void)y, (void)width, (void)height, (void)maximized, 0;
}