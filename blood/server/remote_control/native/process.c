// What Blood's std does not give: this process's ID and whether another one still runs.
#include <stdint.h>

#ifdef _WIN32
#include <windows.h>

uint32_t cn_pid(void) { return GetCurrentProcessId(); }

int32_t cn_pid_alive(uint32_t pid) {
    if (pid == 0) return 0;
    HANDLE process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, pid);
    if (!process) return GetLastError() == ERROR_ACCESS_DENIED;
    DWORD code = 0;
    BOOL read = GetExitCodeProcess(process, &code);
    CloseHandle(process);
    return read && code == STILL_ACTIVE;
}
#else
#include <errno.h>
#include <signal.h>
#include <unistd.h>

uint32_t cn_pid(void) { return (uint32_t)getpid(); }

int32_t cn_pid_alive(uint32_t pid) {
    if (pid == 0 || pid > INT32_MAX) return 0;
    return kill((pid_t)pid, 0) == 0 || errno == EPERM;
}
#endif
