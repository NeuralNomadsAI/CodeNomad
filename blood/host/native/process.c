// What `std.sys` process handling lacks (../process.blood).
#include <stdbool.h>
#include <stdint.h>

#ifdef _WIN32
#include <windows.h>

bool cnh_signal_group(uint32_t pid) { return (void)pid, false; }
void cnh_allow_foreground(uint32_t pid) { AllowSetForegroundWindow(pid); }

uint64_t cnh_total_memory(void) {
    MEMORYSTATUSEX status = {.dwLength = sizeof status};
    return GlobalMemoryStatusEx(&status) ? status.ullTotalPhys : 0;
}

#else
#include <signal.h>
#include <unistd.h>
#ifdef __APPLE__
#include <sys/sysctl.h>
#endif

// SIGTERM to the group `pid` leads. Only while the leader is unreaped, so the ID is still its own.
bool cnh_signal_group(uint32_t pid) { return pid > 1 && kill(-(pid_t)pid, SIGTERM) == 0; }
void cnh_allow_foreground(uint32_t pid) { (void)pid; }

uint64_t cnh_total_memory(void) {
#ifdef __APPLE__
    uint64_t bytes = 0;
    size_t len = sizeof bytes;
    return sysctlbyname("hw.memsize", &bytes, &len, NULL, 0) == 0 ? bytes : 0;
#else
    long pages = sysconf(_SC_PHYS_PAGES), size = sysconf(_SC_PAGESIZE);
    return pages > 0 && size > 0 ? (uint64_t)pages * (uint64_t)size : 0;
#endif
}
#endif
