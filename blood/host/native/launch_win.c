// Second launches over a user-only named pipe (../second_launch.blood). Windows side.
// The mutex owner serves; both ends check the peer's kernel-attested PID, user SID and session.
#include "launch.h"

#include <windows.h>
#include <sddl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define IO_MS 500
#define CONNECT_MS 1000

struct Launch {
    HANDLE stop, mutex, pipe;
    atomic_bool focus_existing;
    bool owned, offered;
    wchar_t mutex_name[240], pipe_name[240];
};

typedef struct {
    _Alignas(8) BYTE bytes[SECURITY_MAX_SID_SIZE + sizeof(TOKEN_USER)];
} UserSid;

static PSID token_sid(HANDLE process, UserSid *out) {
    HANDLE token;
    DWORD len = 0;
    if (!OpenProcessToken(process, TOKEN_QUERY, &token)) return NULL;
    BOOL ok = GetTokenInformation(token, TokenUser, out->bytes, sizeof out->bytes, &len);
    CloseHandle(token);
    return ok ? ((TOKEN_USER *)out->bytes)->User.Sid : NULL;
}

static bool same_user(ULONG pid) {
    UserSid mine, theirs;
    DWORD my_session, their_session;
    PSID me = token_sid(GetCurrentProcess(), &mine);
    if (!pid || !me || !ProcessIdToSessionId(GetCurrentProcessId(), &my_session) ||
        !ProcessIdToSessionId(pid, &their_session) || my_session != their_session)
        return false;
    HANDLE peer = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, pid);
    if (!peer) return false;
    PSID them = token_sid(peer, &theirs);
    bool same = them && EqualSid(me, them);
    CloseHandle(peer);
    return same;
}

// `Local\codenomad-rune-owner-<session>-<sid>-<scope>` and the pipe of the same tag.
static bool names(const uint8_t *scope, size_t len, wchar_t mutex[240], wchar_t pipe[240]) {
    UserSid user;
    DWORD session;
    PSID sid = token_sid(GetCurrentProcess(), &user);
    if (!sid || !ProcessIdToSessionId(GetCurrentProcessId(), &session)) return false;
    wchar_t tag[240];
    int n = _snwprintf(tag, 240, L"%lu-", session);
    for (DWORD i = 0; i < GetLengthSid(sid) && n < 230; i++)
        n += _snwprintf(tag + n, 240 - n, L"%02x", ((const BYTE *)sid)[i]);
    tag[n++] = L'-';
    for (size_t i = 0; i < len && i < 96 && n < 239; i++) {
        uint8_t c = scope[i];
        if ((c & 0xC0) == 0x80) continue;  // one '-' per character, not per byte
        tag[n++] = (c < 128 && (isalnum(c) || c == '.' || c == '_' || c == '-')) ? c : L'-';
    }
    tag[n] = 0;
    _snwprintf(mutex, 239, L"Local\\codenomad-rune-owner-%ls", tag);
    _snwprintf(pipe, 239, L"\\\\.\\pipe\\codenomad-rune-launch-%ls", tag);
    mutex[239] = pipe[239] = 0;
    return true;
}

// A DACL that grants the current user alone.
static bool user_security(UserSid *user, ACL *acl, DWORD acl_len, SECURITY_DESCRIPTOR *sd, SECURITY_ATTRIBUTES *sa) {
    PSID sid = token_sid(GetCurrentProcess(), user);
    if (!sid || !InitializeSecurityDescriptor(sd, SECURITY_DESCRIPTOR_REVISION) ||
        !InitializeAcl(acl, acl_len, ACL_REVISION) || !AddAccessAllowedAce(acl, ACL_REVISION, GENERIC_ALL, sid) ||
        !SetSecurityDescriptorDacl(sd, TRUE, acl, FALSE))
        return false;
    *sa = (SECURITY_ATTRIBUTES){sizeof *sa, sd, FALSE};
    return true;
}

// Finishes overlapped I/O, cancelling on timeout or stop; the kernel has released `ov` on return.
static bool finish(HANDLE pipe, OVERLAPPED *ov, BOOL started, HANDLE stop, DWORD timeout, DWORD *moved) {
    if (!started) {
        DWORD error = GetLastError();
        if (error == ERROR_PIPE_CONNECTED) return true;
        if (error != ERROR_IO_PENDING) return false;
    }
    HANDLE handles[2] = {ov->hEvent, stop};
    if (WaitForMultipleObjects(stop ? 2 : 1, handles, FALSE, timeout) == WAIT_OBJECT_0)
        return GetOverlappedResult(pipe, ov, moved, FALSE);
    CancelIoEx(pipe, ov);
    GetOverlappedResult(pipe, ov, moved, TRUE);
    return false;
}

static size_t receive(HANDLE pipe, HANDLE stop, char *out, DWORD cap) {
    OVERLAPPED ov = {.hEvent = CreateEventW(NULL, TRUE, FALSE, NULL)};
    DWORD n = 0;
    bool ok = ov.hEvent && finish(pipe, &ov, ReadFile(pipe, out, cap, NULL, &ov), stop, IO_MS, &n);
    if (ov.hEvent) CloseHandle(ov.hEvent);
    return ok ? n : 0;
}

static bool send_text(HANDLE pipe, HANDLE stop, const char *text) {
    OVERLAPPED ov = {.hEvent = CreateEventW(NULL, TRUE, FALSE, NULL)};
    DWORD n = 0, len = (DWORD)strlen(text);
    bool ok = ov.hEvent && finish(pipe, &ov, WriteFile(pipe, text, len, NULL, &ov), stop, IO_MS, &n) && n == len;
    if (ov.hEvent) CloseHandle(ov.hEvent);
    return ok;
}

bool cnh_launch_focus(const uint8_t *scope, size_t len, const uint8_t *token, size_t token_len, bool require_token) {
    (void)token, (void)token_len, (void)require_token;  // activation tokens are a Linux matter
    wchar_t mutex[240], name[240];
    if (!names(scope, len, mutex, name)) return false;
    ULONGLONG deadline = GetTickCount64() + CONNECT_MS;
    HANDLE pipe;
    for (;;) {
        // Identification only: the server cannot impersonate this process.
        pipe = CreateFileW(name, GENERIC_READ | GENERIC_WRITE, 0, NULL, OPEN_EXISTING,
                           FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION, NULL);
        if (pipe != INVALID_HANDLE_VALUE) break;
        if (GetLastError() != ERROR_PIPE_BUSY || GetTickCount64() >= deadline) return false;
        WaitNamedPipeW(name, 200);
    }
    ULONG server = 0;
    char reply[64] = {0}, expected[32];
    bool focused = false;
    if (GetNamedPipeServerProcessId(pipe, &server) && same_user(server) && send_text(pipe, NULL, "ASK\n")) {
        size_t n = receive(pipe, NULL, reply, sizeof reply - 1);
        reply[n] = 0;
        unsigned long announced = 0;
        // Any other answer, including `ATTACH` from a 2.0.7 window, means: open a new window.
        if (sscanf(reply, "FOCUS %lu", &announced) == 1 && announced == server) {
            snprintf(expected, sizeof expected, "FOCUS %lu", server);
            if (!strncmp(reply, expected, strlen(expected))) {
                AllowSetForegroundWindow(server);
                if (send_text(pipe, NULL, "OK\n")) {
                    char done[16];
                    size_t d = receive(pipe, NULL, done, sizeof done);
                    focused = d >= 5 && !memcmp(done, "DONE\n", 5);
                }
            }
        }
    }
    CloseHandle(pipe);
    return focused;
}

uint64_t cnh_launch_open(const uint8_t *scope, size_t len) {
    Launch *l = calloc(1, sizeof *l);
    if (!l) return 0;
    l->pipe = INVALID_HANDLE_VALUE;
    UserSid user;
    _Alignas(8) BYTE acl[256];
    SECURITY_DESCRIPTOR sd;
    SECURITY_ATTRIBUTES sa;
    if (names(scope, len, l->mutex_name, l->pipe_name) &&
        user_security(&user, (ACL *)acl, sizeof acl, &sd, &sa) &&
        (l->stop = CreateEventW(NULL, TRUE, FALSE, NULL)) &&
        (l->mutex = CreateMutexW(&sa, FALSE, l->mutex_name)))
        return (uint64_t)(uintptr_t)l;
    cnh_launch_close((uint64_t)(uintptr_t)l);
    return 0;
}

static bool create_pipe(Launch *l) {
    UserSid user;
    _Alignas(8) BYTE acl[256];
    SECURITY_DESCRIPTOR sd;
    SECURITY_ATTRIBUTES sa;
    if (!user_security(&user, (ACL *)acl, sizeof acl, &sd, &sa)) return false;
    // A departing owner's handle may still be closing.
    for (int i = 0; i < 50; i++) {
        l->pipe = CreateNamedPipeW(l->pipe_name, PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE | FILE_FLAG_OVERLAPPED,
                                   PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS, 1, 512, 512,
                                   IO_MS, &sa);
        if (l->pipe != INVALID_HANDLE_VALUE) return true;
        if (GetLastError() != ERROR_ACCESS_DENIED || WaitForSingleObject(l->stop, 10) != WAIT_TIMEOUT) break;
    }
    return false;
}

// Releases the client after its reply: wait for it to close so nothing unread is discarded.
static void hang_up(Launch *l) {
    char eof[4];
    receive(l->pipe, l->stop, eof, sizeof eof);
    DisconnectNamedPipe(l->pipe);
}

// Serves one connected client; true when it asked for focus and confirmed.
static bool serve(Launch *l) {
    ULONG client = 0;
    char ask[16], ack[8];
    if (!GetNamedPipeClientProcessId(l->pipe, &client) || !same_user(client)) return false;
    size_t n = receive(l->pipe, l->stop, ask, sizeof ask);
    // `ATTACH` and `RENEW` come from 2.0.7 windows: `OPEN` tells them to carry on alone.
    bool wants = n >= 4 && !memcmp(ask, "ASK\n", 4);
    if (!wants && !(n >= 7 && !memcmp(ask, "ATTACH\n", 7)) && !(n >= 6 && !memcmp(ask, "RENEW\n", 6))) return false;
    if (!wants || !atomic_load(&l->focus_existing)) {
        if (send_text(l->pipe, l->stop, "OPEN\n")) hang_up(l);
        return false;
    }
    char reply[32];
    snprintf(reply, sizeof reply, "FOCUS %lu\n", GetCurrentProcessId());
    if (!send_text(l->pipe, l->stop, reply)) return false;
    n = receive(l->pipe, l->stop, ack, sizeof ack);
    return n >= 3 && !memcmp(ack, "OK\n", 3) && atomic_load(&l->focus_existing);
}

bool cnh_launch_next(uint64_t handle, uint8_t *token, size_t cap, uint32_t *token_len) {
    Launch *l = (Launch *)(uintptr_t)handle;
    (void)token, (void)cap;
    *token_len = 0;
    if (!l->owned) {
        HANDLE handles[2] = {l->stop, l->mutex};
        DWORD got = WaitForMultipleObjects(2, handles, FALSE, INFINITE);
        if (got != WAIT_OBJECT_0 + 1 && got != WAIT_ABANDONED_0 + 1) return false;
        l->owned = true;
    }
    while (WaitForSingleObject(l->stop, 0) == WAIT_TIMEOUT && (l->pipe != INVALID_HANDLE_VALUE || create_pipe(l))) {
        OVERLAPPED ov = {.hEvent = CreateEventW(NULL, TRUE, FALSE, NULL)};
        DWORD moved;
        if (!ov.hEvent) break;
        bool connected = finish(l->pipe, &ov, ConnectNamedPipe(l->pipe, &ov), l->stop, INFINITE, &moved);
        CloseHandle(ov.hEvent);
        if (connected && serve(l)) return l->offered = true;
        DisconnectNamedPipe(l->pipe);
    }
    // Stopped: the thread that owns the mutex gives it up here.
    if (l->pipe != INVALID_HANDLE_VALUE) CloseHandle(l->pipe);
    l->pipe = INVALID_HANDLE_VALUE;
    ReleaseMutex(l->mutex);
    l->owned = false;
    return false;
}

void cnh_launch_done(uint64_t handle) {
    Launch *l = (Launch *)(uintptr_t)handle;
    if (!l->offered) return;
    l->offered = false;
    if (atomic_load(&l->focus_existing) && send_text(l->pipe, l->stop, "DONE\n"))
        hang_up(l);
    else
        DisconnectNamedPipe(l->pipe);
}

void cnh_launch_focus_existing(uint64_t handle, bool on) { atomic_store(&((Launch *)(uintptr_t)handle)->focus_existing, on); }

void cnh_launch_stop(uint64_t handle) { SetEvent(((Launch *)(uintptr_t)handle)->stop); }

void cnh_launch_close(uint64_t handle) {
    Launch *l = (Launch *)(uintptr_t)handle;
    if (l->pipe != INVALID_HANDLE_VALUE) CloseHandle(l->pipe);
    if (l->mutex) CloseHandle(l->mutex);
    if (l->stop) CloseHandle(l->stop);
    free(l);
}
