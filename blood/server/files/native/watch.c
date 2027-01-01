// Non-recursive directory watches, polled: ReadDirectoryChangesW on a completion port, inotify, or
// FSEvents. The caller serialises every call. A change is three bytes: the id (little endian), then
// flags (1 changed, 2 a .gitignore, 4 an .ignore). Id 0xFFFF means events were lost.
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

// Twice the watches the server keeps: a removed one holds its slot until the system lets go of it.
#define CN_SLOTS 512
#define CN_ALL 0xFFFF

static int cn_ignore_flag(const char *name) {
#ifdef _WIN32
    if (_stricmp(name, ".gitignore") == 0) return 2;
    if (_stricmp(name, ".ignore") == 0) return 4;
#else
    if (strcasecmp(name, ".gitignore") == 0) return 2;
    if (strcasecmp(name, ".ignore") == 0) return 4;
#endif
    return 0;
}

static int64_t cn_report(uint8_t *marks, int lost, uint8_t *out, size_t cap) {
    size_t at = 0;
    if (lost && cap >= 3) { out[0] = 0xFF; out[1] = 0xFF; out[2] = 1; at = 3; }
    for (int i = 0; i < CN_SLOTS && at + 3 <= cap; i++) {
        if (!marks[i]) continue;
        out[at] = (uint8_t)(i & 0xFF);
        out[at + 1] = (uint8_t)(i >> 8);
        out[at + 2] = marks[i];
        marks[i] = 0;
        at += 3;
    }
    return (int64_t)at;
}

#ifdef _WIN32
#include <windows.h>

typedef struct {
    HANDLE dir;
    OVERLAPPED over;
    int pending, removed;
    DWORD buffer[4096];
} Watch;

typedef struct {
    HANDLE port;
    Watch *slot[CN_SLOTS];
    uint8_t marks[CN_SLOTS];
} Watcher;

static int cn_arm(Watch *w) {
    memset(&w->over, 0, sizeof w->over);
    w->pending = ReadDirectoryChangesW(w->dir, w->buffer, sizeof w->buffer, FALSE,
        FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME | FILE_NOTIFY_CHANGE_ATTRIBUTES |
        FILE_NOTIFY_CHANGE_SIZE | FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_CREATION |
        FILE_NOTIFY_CHANGE_SECURITY, NULL, &w->over, NULL) != 0;
    return w->pending;
}

static void cn_free_slot(Watcher *r, int i) {
    CloseHandle(r->slot[i]->dir);
    free(r->slot[i]);
    r->slot[i] = NULL;
    r->marks[i] = 0;
}

int64_t cn_watch_open(void) {
    Watcher *r = calloc(1, sizeof *r);
    if (!r) return 0;
    r->port = CreateIoCompletionPort(INVALID_HANDLE_VALUE, NULL, 0, 1);
    if (!r->port) { free(r); return 0; }
    return (int64_t)(intptr_t)r;
}

int64_t cn_watch_add(int64_t handle, const uint8_t *path, size_t len) {
    Watcher *r = (Watcher *)(intptr_t)handle;
    int i = 0;
    while (i < CN_SLOTS && r->slot[i]) i++;
    if (i == CN_SLOTS || len == 0 || len > 32000 || memchr(path, 0, len)) return -1;
    wchar_t *wide = malloc((len + 8) * sizeof *wide);
    if (!wide) return -1;
    int n = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, (const char *)path, (int)len, wide + 4, (int)len);
    if (n <= 0) { free(wide); return -1; }
    wide[n + 4] = 0;
    // Long drive paths need the verbatim prefix.
    wchar_t *name = wide + 4;
    if (n >= 248 && name[1] == L':') { memcpy(wide, L"\\\\?\\", 4 * sizeof *wide); name = wide; }
    HANDLE dir = CreateFileW(name, FILE_LIST_DIRECTORY, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                             NULL, OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED, NULL);
    free(wide);
    if (dir == INVALID_HANDLE_VALUE) return -1;
    Watch *w = calloc(1, sizeof *w);
    if (!w || !CreateIoCompletionPort(dir, r->port, (ULONG_PTR)i, 0)) { free(w); CloseHandle(dir); return -1; }
    w->dir = dir;
    if (!cn_arm(w)) { free(w); CloseHandle(dir); return -1; }
    r->slot[i] = w;
    return i;
}

void cn_watch_remove(int64_t handle, int64_t id) {
    Watcher *r = (Watcher *)(intptr_t)handle;
    if (id < 0 || id >= CN_SLOTS || !r->slot[id]) return;
    Watch *w = r->slot[id];
    w->removed = 1;
    r->marks[id] = 0;
    // The buffer stays until the cancelled read has completed.
    if (!w->pending) cn_free_slot(r, (int)id);
    else CancelIoEx(w->dir, &w->over);
}

// Takes one completion; false when there is none.
static int cn_complete(Watcher *r, DWORD wait) {
    DWORD bytes = 0;
    ULONG_PTR key = 0;
    OVERLAPPED *over = NULL;
    BOOL ok = GetQueuedCompletionStatus(r->port, &bytes, &key, &over, wait);
    if (!over) return 0;
    if (key >= CN_SLOTS || !r->slot[key]) return 1;
    Watch *w = r->slot[key];
    w->pending = 0;
    if (w->removed) { cn_free_slot(r, (int)key); return 1; }
    // A failure is the directory going away: reported once, not armed again.
    r->marks[key] |= 1;
    if (!ok) return 1;
    const uint8_t *at = (const uint8_t *)w->buffer;
    while (bytes) {
        const FILE_NOTIFY_INFORMATION *info = (const FILE_NOTIFY_INFORMATION *)at;
        char name[32];
        int n = WideCharToMultiByte(CP_UTF8, 0, info->FileName, (int)(info->FileNameLength / sizeof(wchar_t)),
                                    name, sizeof name - 1, NULL, NULL);
        if (n > 0) { name[n] = 0; r->marks[key] |= (uint8_t)cn_ignore_flag(name); }
        if (!info->NextEntryOffset) break;
        at += info->NextEntryOffset;
    }
    cn_arm(w);
    return 1;
}

int64_t cn_watch_poll(int64_t handle, uint8_t *out, size_t cap) {
    Watcher *r = (Watcher *)(intptr_t)handle;
    // Bounded, so that a directory written without pause cannot keep the caller here.
    for (int n = 0; n < 2 * CN_SLOTS && cn_complete(r, 0); n++) {}
    return cn_report(r->marks, 0, out, cap);
}

void cn_watch_close(int64_t handle) {
    Watcher *r = (Watcher *)(intptr_t)handle;
    for (int i = 0; i < CN_SLOTS; i++) cn_watch_remove(handle, i);
    // Whatever the system still holds after a second is leaked rather than freed under it.
    for (int left = 1; left;) {
        left = 0;
        for (int i = 0; i < CN_SLOTS; i++) left |= r->slot[i] != NULL;
        if (left && !cn_complete(r, 1000)) return;
    }
    CloseHandle(r->port);
    free(r);
}

#elif defined(__linux__)
#include <strings.h>
#include <sys/inotify.h>
#include <unistd.h>

typedef struct {
    int fd;
    int wd[CN_SLOTS]; // the descriptor plus one; 0 is free
    uint8_t marks[CN_SLOTS];
} Watcher;

int64_t cn_watch_open(void) {
    Watcher *r = calloc(1, sizeof *r);
    if (!r) return 0;
    r->fd = inotify_init1(IN_NONBLOCK | IN_CLOEXEC);
    if (r->fd < 0) { free(r); return 0; }
    return (int64_t)(intptr_t)r;
}

int64_t cn_watch_add(int64_t handle, const uint8_t *path, size_t len) {
    Watcher *r = (Watcher *)(intptr_t)handle;
    char name[4096];
    int i = 0;
    while (i < CN_SLOTS && r->wd[i]) i++;
    if (i == CN_SLOTS || len == 0 || len >= sizeof name || memchr(path, 0, len)) return -1;
    memcpy(name, path, len);
    name[len] = 0;
    int wd = inotify_add_watch(r->fd, name, IN_CREATE | IN_DELETE | IN_MODIFY | IN_ATTRIB | IN_CLOSE_WRITE |
                               IN_MOVED_FROM | IN_MOVED_TO | IN_DELETE_SELF | IN_MOVE_SELF | IN_ONLYDIR);
    if (wd < 0) return -1;
    r->wd[i] = wd + 1;
    return i;
}

void cn_watch_remove(int64_t handle, int64_t id) {
    Watcher *r = (Watcher *)(intptr_t)handle;
    if (id < 0 || id >= CN_SLOTS || !r->wd[id]) return;
    int wd = r->wd[id];
    r->wd[id] = 0;
    r->marks[id] = 0;
    // Two names of one directory share a descriptor.
    for (int i = 0; i < CN_SLOTS; i++) if (r->wd[i] == wd) return;
    inotify_rm_watch(r->fd, wd - 1);
}

int64_t cn_watch_poll(int64_t handle, uint8_t *out, size_t cap) {
    Watcher *r = (Watcher *)(intptr_t)handle;
    _Alignas(struct inotify_event) char buffer[16384];
    int lost = 0;
    for (int round = 0; round < 64; round++) {
        ssize_t n = read(r->fd, buffer, sizeof buffer);
        if (n <= 0) break;
        for (char *at = buffer; at < buffer + n;) {
            const struct inotify_event *event = (const struct inotify_event *)at;
            at += sizeof *event + event->len;
            if (event->mask & IN_Q_OVERFLOW) { lost = 1; continue; }
            if (event->mask & IN_IGNORED) continue;
            int flags = 1 | (event->len ? cn_ignore_flag(event->name) : 0);
            for (int i = 0; i < CN_SLOTS; i++) if (r->wd[i] == event->wd + 1) r->marks[i] |= (uint8_t)flags;
        }
    }
    return cn_report(r->marks, lost, out, cap);
}

void cn_watch_close(int64_t handle) {
    Watcher *r = (Watcher *)(intptr_t)handle;
    close(r->fd);
    free(r);
}

#elif defined(__APPLE__)
#include <CoreServices/CoreServices.h>
#include <pthread.h>
#include <strings.h>

typedef struct Watcher Watcher;
typedef struct {
    Watcher *owner;
    int id;
    FSEventStreamRef stream;
    size_t len;
    char path[];
} Watch;

struct Watcher {
    pthread_mutex_t lock; // guards the marks, written by the event queue
    dispatch_queue_t queue;
    Watch *slot[CN_SLOTS];
    uint8_t marks[CN_SLOTS];
    int lost;
};

static void cn_events(ConstFSEventStreamRef stream, void *info, size_t count, void *paths,
                      const FSEventStreamEventFlags flags[], const FSEventStreamEventId ids[]) {
    (void)stream; (void)ids;
    Watch *w = info;
    char **path = paths;
    pthread_mutex_lock(&w->owner->lock);
    for (size_t i = 0; i < count; i++) {
        size_t n = strlen(path[i]);
        while (n > 1 && path[i][n - 1] == '/') n--;
        const char *slash = path[i] + n;
        while (slash > path[i] && slash[-1] != '/') slash--;
        size_t parent = slash > path[i] ? (size_t)(slash - path[i]) - 1 : 0;
        int own = n == w->len && memcmp(path[i], w->path, n) == 0;
        int child = parent == w->len && memcmp(path[i], w->path, parent) == 0;
        // A coalesced event names an ancestor of what changed.
        int above = n < w->len && memcmp(path[i], w->path, n) == 0 && w->path[n] == '/';
        if (own || child || above) w->owner->marks[w->id] |= (uint8_t)(1 | (child ? cn_ignore_flag(slash) : 0));
        if (flags[i] & (kFSEventStreamEventFlagUserDropped | kFSEventStreamEventFlagKernelDropped)) w->owner->lost = 1;
    }
    pthread_mutex_unlock(&w->owner->lock);
}

static void cn_nothing(void *unused) { (void)unused; }

int64_t cn_watch_open(void) {
    Watcher *r = calloc(1, sizeof *r);
    if (!r) return 0;
    r->queue = dispatch_queue_create("codenomad.files", DISPATCH_QUEUE_SERIAL);
    if (!r->queue || pthread_mutex_init(&r->lock, NULL)) { free(r); return 0; }
    return (int64_t)(intptr_t)r;
}

int64_t cn_watch_add(int64_t handle, const uint8_t *path, size_t len) {
    Watcher *r = (Watcher *)(intptr_t)handle;
    int i = 0;
    while (i < CN_SLOTS && r->slot[i]) i++;
    if (i == CN_SLOTS || len == 0 || len > 32000 || memchr(path, 0, len)) return -1;
    Watch *w = calloc(1, sizeof *w + len + 1);
    if (!w) return -1;
    w->owner = r;
    w->id = i;
    w->len = len;
    memcpy(w->path, path, len);
    CFStringRef name = CFStringCreateWithBytes(NULL, path, (CFIndex)len, kCFStringEncodingUTF8, false);
    CFArrayRef names = name ? CFArrayCreate(NULL, (const void **)&name, 1, &kCFTypeArrayCallBacks) : NULL;
    FSEventStreamContext context = {0, w, NULL, NULL, NULL};
    if (names) w->stream = FSEventStreamCreate(NULL, cn_events, &context, names, kFSEventStreamEventIdSinceNow, 0.05,
        kFSEventStreamCreateFlagFileEvents | kFSEventStreamCreateFlagNoDefer | kFSEventStreamCreateFlagWatchRoot);
    if (names) CFRelease(names);
    if (name) CFRelease(name);
    if (!w->stream) { free(w); return -1; }
    FSEventStreamSetDispatchQueue(w->stream, r->queue);
    if (!FSEventStreamStart(w->stream)) {
        FSEventStreamInvalidate(w->stream);
        FSEventStreamRelease(w->stream);
        free(w);
        return -1;
    }
    r->slot[i] = w;
    return i;
}

void cn_watch_remove(int64_t handle, int64_t id) {
    Watcher *r = (Watcher *)(intptr_t)handle;
    if (id < 0 || id >= CN_SLOTS || !r->slot[id]) return;
    Watch *w = r->slot[id];
    FSEventStreamStop(w->stream);
    FSEventStreamInvalidate(w->stream);
    FSEventStreamRelease(w->stream);
    dispatch_sync_f(r->queue, NULL, cn_nothing);
    free(w);
    r->slot[id] = NULL;
    r->marks[id] = 0;
}

int64_t cn_watch_poll(int64_t handle, uint8_t *out, size_t cap) {
    Watcher *r = (Watcher *)(intptr_t)handle;
    pthread_mutex_lock(&r->lock);
    int64_t n = cn_report(r->marks, r->lost, out, cap);
    r->lost = 0;
    pthread_mutex_unlock(&r->lock);
    return n;
}

void cn_watch_close(int64_t handle) {
    Watcher *r = (Watcher *)(intptr_t)handle;
    for (int i = 0; i < CN_SLOTS; i++) cn_watch_remove(handle, i);
    dispatch_release(r->queue);
    pthread_mutex_destroy(&r->lock);
    free(r);
}

#else
int64_t cn_watch_open(void) { return 0; }
int64_t cn_watch_add(int64_t h, const uint8_t *p, size_t n) { (void)h; (void)p; (void)n; return -1; }
void cn_watch_remove(int64_t h, int64_t id) { (void)h; (void)id; }
int64_t cn_watch_poll(int64_t h, uint8_t *out, size_t cap) { (void)h; (void)out; (void)cap; return 0; }
void cn_watch_close(int64_t h) { (void)h; }
#endif
