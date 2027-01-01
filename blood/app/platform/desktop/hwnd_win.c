// The system window behind a `ui` window (caption.blood).
#include <stdint.h>

void *blood_win_hwnd_for_host(uint64_t host);

uint64_t cnp_window_handle(uint64_t host) { return (uint64_t)(uintptr_t)blood_win_hwnd_for_host(host); }
