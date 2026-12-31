// Second launches over a user-private socket (../second_launch.blood). Linux and macOS side.
// The `flock` holder serves a 0600 socket in a 0700 directory and checks the peer's user.
#include "launch.h"

#include <errno.h>
#include <fcntl.h>
#include <inttypes.h>
#include <poll.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/file.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/time.h>
#include <sys/un.h>
#include <unistd.h>

#define IO_MS 500
#define TAKEOVER_POLL_MS 50
#define ACK_LIMIT 516
#define CAPABILITY " TOKEN\n"

struct Launch {
    int stop[2], lock, listener, client;
    atomic_bool focus_existing;
    char lock_path[108], socket_path[108];
};

static bool private_dir(const char *path) {
    struct stat st;
    return lstat(path, &st) == 0 && S_ISDIR(st.st_mode) && st.st_uid == geteuid() && (st.st_mode & 077) == 0;
}

static bool ensure_dir(const char *path) {
    if (strlen(path) > 64) return false;
    if (mkdir(path, 0700) == 0)
        chmod(path, 0700);
    else if (errno != EEXIST)
        return false;
    return private_dir(path);
}

static bool socket_dir(char out[72]) {
    const char *base = getenv("XDG_RUNTIME_DIR");
    if (base && base[0] == '/' && private_dir(base) && snprintf(out, 72, "%s/cn-rune", base) < 72 && ensure_dir(out))
        return true;
#ifdef __APPLE__
    base = getenv("TMPDIR");
    if (base && base[0] == '/' && strlen(base) <= 54 && snprintf(out, 72, "%s/cn-rune", base) < 72 && ensure_dir(out))
        return true;
#endif
    snprintf(out, 72, "/tmp/cn-rune-%u", (unsigned)geteuid());
    return ensure_dir(out);
}

static bool scope_paths(const uint8_t *scope, size_t len, char lock[108], char sock[108]) {
    if (!len || len > 64) return false;
    uint64_t hash = 0xcbf29ce484222325u;
    for (size_t i = 0; i < len; i++) {
        uint8_t c = scope[i];
        if (!((c | 32) >= 'a' && (c | 32) <= 'z') && !(c >= '0' && c <= '9') && c != '-' && c != '_') return false;
        hash = (hash ^ c) * 0x00000100000001b3u;
    }
    char dir[72];
    if (!socket_dir(dir)) return false;
    snprintf(lock, 108, "%s/l%016" PRIx64 ".lock", dir, hash);
    return snprintf(sock, 108, "%s/l%016" PRIx64 ".sock", dir, hash) < 100;
}

static bool same_user(int fd) {
#ifdef __linux__
    struct ucred cred;
    socklen_t len = sizeof cred;
    return getsockopt(fd, SOL_SOCKET, SO_PEERCRED, &cred, &len) == 0 && len == sizeof cred && cred.uid == geteuid();
#else
    uid_t user;
    gid_t group;
    return getpeereid(fd, &user, &group) == 0 && user == geteuid();
#endif
}

static void set_timeouts(int fd) {
    struct timeval t = {.tv_usec = IO_MS * 1000};
    setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &t, sizeof t);
    setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &t, sizeof t);
#ifdef __APPLE__
    int on = 1;
    setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &on, sizeof on);
#endif
}

static bool send_text(int fd, const char *text) {
    size_t len = strlen(text);
#ifdef MSG_NOSIGNAL
    return send(fd, text, len, MSG_NOSIGNAL) == (ssize_t)len;
#else
    return send(fd, text, len, 0) == (ssize_t)len;
#endif
}

// One line of at most `cap - 1` bytes, newline included.
static size_t read_line(int fd, char *out, size_t cap) {
    size_t n = 0;
    while (n + 1 < cap && recv(fd, out + n, 1, 0) == 1)
        if (out[n++] == '\n') break;
    out[n] = 0;
    return n;
}

static void hang_up(int fd) {
    char eof[4];
    (void)!recv(fd, eof, sizeof eof, 0);
    close(fd);
}

static bool usable_token(const char *token, size_t len) {
    if (!len || len > ACK_LIMIT - 4) return false;
    for (size_t i = 0; i < len; i++)
        if (token[i] <= ' ' || token[i] > '~') return false;
    return true;
}

bool cnh_launch_focus(const uint8_t *scope, size_t len, const uint8_t *token, size_t token_len, bool require_token) {
    if (!usable_token((const char *)token, token_len)) token_len = 0;
    if (require_token && !token_len) return false;
    char lock[108], path[108];
    if (!scope_paths(scope, len, lock, path)) return false;
    struct sockaddr_un addr = {.sun_family = AF_UNIX};
    memcpy(addr.sun_path, path, strlen(path) + 1);
    int fd = socket(AF_UNIX, SOCK_STREAM, 0);
    if (fd < 0) return false;
    fcntl(fd, F_SETFD, FD_CLOEXEC);
    set_timeouts(fd);
    bool focused = false;
    char offer[512];
    if (connect(fd, (struct sockaddr *)&addr, sizeof addr) == 0 && same_user(fd) && send_text(fd, "ASK\n")) {
        size_t n = read_line(fd, offer, sizeof offer);
        // Any other answer, including `ATTACH` from a 2.0.7 window, means: open a new window.
        if (n >= 6 && !memcmp(offer, "FOCUS ", 6)) {
            bool takes_token = n >= 7 && !strcmp(offer + n - 7, CAPABILITY);
            char ack[ACK_LIMIT + 1] = "OK\n";
            if (takes_token && token_len) snprintf(ack, sizeof ack, "OK %.*s\n", (int)token_len, (const char *)token);
            char done[6];
            focused = !(require_token && !takes_token) && send_text(fd, ack) && read_line(fd, done, sizeof done) == 5 &&
                      !memcmp(done, "DONE\n", 5);
        }
    }
    close(fd);
    return focused;
}

uint64_t cnh_launch_open(const uint8_t *scope, size_t len) {
    Launch *l = calloc(1, sizeof *l);
    if (!l) return 0;
    l->lock = l->listener = l->client = l->stop[0] = l->stop[1] = -1;
    if (scope_paths(scope, len, l->lock_path, l->socket_path) && pipe(l->stop) == 0) {
        for (int i = 0; i < 2; i++) {
            fcntl(l->stop[i], F_SETFD, FD_CLOEXEC);
            fcntl(l->stop[i], F_SETFL, O_NONBLOCK);
        }
        return (uint64_t)(uintptr_t)l;
    }
    cnh_launch_close((uint64_t)(uintptr_t)l);
    return 0;
}

static bool stopped(Launch *l, int timeout_ms) {
    struct pollfd p = {.fd = l->stop[0], .events = POLLIN};
    return poll(&p, 1, timeout_ms) > 0;
}

static bool take_lock(Launch *l) {
    int fd = open(l->lock_path, O_RDWR | O_CREAT | O_NOFOLLOW | O_CLOEXEC, 0600);
    struct stat st;
    if (fd >= 0 && fstat(fd, &st) == 0 && S_ISREG(st.st_mode) && st.st_nlink == 1 && st.st_uid == geteuid() &&
        flock(fd, LOCK_EX | LOCK_NB) == 0) {
        l->lock = fd;
        return true;
    }
    if (fd >= 0) close(fd);
    return false;
}

static bool listen_here(Launch *l) {
    struct sockaddr_un addr = {.sun_family = AF_UNIX};
    memcpy(addr.sun_path, l->socket_path, strlen(l->socket_path) + 1);
    unlink(l->socket_path);
    l->listener = socket(AF_UNIX, SOCK_STREAM, 0);
    if (l->listener < 0) return false;
    fcntl(l->listener, F_SETFD, FD_CLOEXEC);
    if (bind(l->listener, (struct sockaddr *)&addr, sizeof addr) != 0 || listen(l->listener, 16) != 0) return false;
    chmod(l->socket_path, 0600);
    return fcntl(l->listener, F_SETFL, O_NONBLOCK) == 0;
}

// Serves one client; true (keeping it) when it asked for focus and confirmed.
static bool serve(Launch *l, int fd, uint8_t *token, size_t cap, uint32_t *token_len) {
    char ask[17], ack[ACK_LIMIT + 1];
    set_timeouts(fd);
    if (!same_user(fd)) return close(fd), false;
    read_line(fd, ask, sizeof ask);
    bool wants = !strcmp(ask, "ASK\n");
    if (!wants && strcmp(ask, "ATTACH\n") && strcmp(ask, "RENEW\n")) return close(fd), false;
    if (!wants || !atomic_load(&l->focus_existing)) {
        if (send_text(fd, "OPEN\n"))
            hang_up(fd);
        else
            close(fd);
        return false;
    }
    char reply[32];
    snprintf(reply, sizeof reply, "FOCUS %d" CAPABILITY, (int)getpid());
    if (!send_text(fd, reply)) return close(fd), false;
    size_t n = read_line(fd, ack, sizeof ack);
    bool bare = !strcmp(ack, "OK\n");
    bool with_token = n > 4 && !memcmp(ack, "OK ", 3) && ack[n - 1] == '\n' && usable_token(ack + 3, n - 4) && n - 4 <= cap;
    if (!(bare || with_token) || !atomic_load(&l->focus_existing)) return close(fd), false;
    if (with_token) {
        memcpy(token, ack + 3, n - 4);
        *token_len = (uint32_t)(n - 4);
    }
    l->client = fd;
    return true;
}

bool cnh_launch_next(uint64_t handle, uint8_t *token, size_t cap, uint32_t *token_len) {
    Launch *l = (Launch *)(uintptr_t)handle;
    *token_len = 0;
    while (l->lock < 0) {
        if (stopped(l, 0)) return false;
        if (!take_lock(l) && stopped(l, TAKEOVER_POLL_MS)) return false;
    }
    bool listening = l->listener >= 0 || listen_here(l);
    while (listening) {
        struct pollfd p[2] = {{.fd = l->stop[0], .events = POLLIN}, {.fd = l->listener, .events = POLLIN}};
        if (poll(p, 2, -1) < 0) {
            if (errno == EINTR) continue;
            break;
        }
        if (p[0].revents) break;
        int fd = accept(l->listener, NULL, NULL);
        if (fd < 0) continue;
        fcntl(fd, F_SETFD, FD_CLOEXEC);
        fcntl(fd, F_SETFL, 0);  // accepted sockets inherit O_NONBLOCK on macOS
        if (serve(l, fd, token, cap, token_len)) return true;
    }
    if (l->listener >= 0) {
        close(l->listener);
        unlink(l->socket_path);
        l->listener = -1;
    }
    flock(l->lock, LOCK_UN);
    close(l->lock);
    l->lock = -1;
    return false;
}

void cnh_launch_done(uint64_t handle) {
    Launch *l = (Launch *)(uintptr_t)handle;
    if (l->client < 0) return;
    if (atomic_load(&l->focus_existing) && send_text(l->client, "DONE\n"))
        hang_up(l->client);
    else
        close(l->client);
    l->client = -1;
}

void cnh_launch_focus_existing(uint64_t handle, bool on) { atomic_store(&((Launch *)(uintptr_t)handle)->focus_existing, on); }

void cnh_launch_stop(uint64_t handle) { (void)!write(((Launch *)(uintptr_t)handle)->stop[1], "x", 1); }

void cnh_launch_close(uint64_t handle) {
    Launch *l = (Launch *)(uintptr_t)handle;
    if (l->client >= 0) close(l->client);
    if (l->stop[0] >= 0) close(l->stop[0]), close(l->stop[1]);
    free(l);
}
