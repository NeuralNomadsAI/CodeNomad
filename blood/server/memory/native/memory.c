// Process generations and the host name, for the memory repository lock shared with the Rust server.
#include <stddef.h>
#include <stdint.h>
#include <string.h>

#ifdef _WIN32
#include <windows.h>

// Creation time in .NET ticks (100 ns since year 1); 0 when the process is gone, -1 when unknown.
int64_t cn_process_started(uint32_t pid) {
    HANDLE h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, pid);
    if (!h) return GetLastError() == ERROR_INVALID_PARAMETER ? 0 : -1;
    FILETIME created, exited, kernel, user;
    DWORD code = 0;
    int64_t out = -1;
    if (GetExitCodeProcess(h, &code)) {
        if (code != STILL_ACTIVE) out = 0;
        else if (GetProcessTimes(h, &created, &exited, &kernel, &user))
            out = (int64_t)(((uint64_t)created.dwHighDateTime << 32) | created.dwLowDateTime) + 504911232000000000LL;
    }
    CloseHandle(h);
    return out;
}

// The name other processes of this computer read: COMPUTERNAME.
int64_t cn_host_name(uint8_t *out, size_t cap) {
    DWORD n = GetEnvironmentVariableA("COMPUTERNAME", (char *)out, (DWORD)cap);
    return n < cap ? (int64_t)n : 0;
}
#else
#include <errno.h>
#include <signal.h>
#include <unistd.h>

// 0 when the process is gone; -1 otherwise (Linux reads the generation from /proc).
int64_t cn_process_started(uint32_t pid) {
    if (pid == 0 || pid > INT32_MAX) return -1;
    return kill((pid_t)pid, 0) != 0 && errno == ESRCH ? 0 : -1;
}

int64_t cn_host_name(uint8_t *out, size_t cap) {
    if (cap == 0 || gethostname((char *)out, cap) != 0) return 0;
    out[cap - 1] = 0;
    return (int64_t)strlen((const char *)out);
}
#endif
