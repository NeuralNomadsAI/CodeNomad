// The contract between `native.blood` and the three hosts. A host holds one engine view per `View`,
// queues what happens to it, and wakes the window; Blood polls the queue and decides. Every function
// runs on the window's thread.
#pragma once
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#ifndef _WIN32
#include <errno.h>
#include <stdio.h>
#include <sys/stat.h>
#endif

enum { KIND_PREVIEW, KIND_SIDECAR, KIND_OFFLINE };
// What happened. `flags`: 1 succeeded or on screen, 2 can go back, 4 can go forward.
enum {
    EV_CREATED = 1,
    EV_STARTING,   // a: URL, id: navigation
    EV_SOURCE,     // a: URL
    EV_COMPLETED,
    EV_HISTORY,
    EV_BLOCKED,
    EV_REPLY,      // id: the call's, a: result
    EV_PROTOCOL,   // a: method, b: params, id: length of the session that ends a
    EV_POPUP,      // id: the new view
    EV_CLOSED,
    EV_LOST,
};
enum { FLAG_OK = 1, FLAG_BACK = 2, FLAG_FORWARD = 4 };

typedef struct Event {
    struct Event *next;
    uint64_t id;
    char *a, *b;
    uint32_t kind, flags;
} Event;

typedef struct { uint64_t id, a_len, b_len; uint32_t kind, flags; } EventHead;

// What one view has to say. `popups` counts those the application has not taken.
typedef struct { uint64_t host; Event *first, *last; int popups; bool closed; } Queue;
enum { MAX_POPUPS = 8 };

// `ui`'s own export: a tick makes the window's loop turn, so the application polls.
uint64_t blood_ui_post_event(uint64_t host, uint64_t kind, uint64_t mods, int64_t a, int64_t b);

// Policy, decided in Blood (`native.blood`). They hold no state.
uint32_t cn_webview_allows(uint32_t download, const uint8_t *url, size_t n, const uint8_t *origin, size_t on,
                           const uint8_t *prefix, size_t pn);
uint64_t cn_webview_origin(const uint8_t *url, size_t n, uint8_t *out, size_t cap);
void cn_webview_created(uint64_t view);
void cn_webview_attached(uint64_t view, const uint8_t *params, size_t n);
uint64_t cn_webview_title(const uint8_t *url, size_t n, const uint8_t *relay, size_t rn, const uint8_t *logical, size_t ln,
                          uint8_t *out, size_t cap);
uint64_t cn_webview_download(const uint8_t *suggested, size_t n, uint64_t attempt, uint8_t *out, size_t cap);

static inline char *text_of(const uint8_t *s, size_t n) {
    char *out = malloc(n + 1);
    if (!out) abort();
    if (n) memcpy(out, s, n);
    out[n] = 0;
    return out;
}

static inline char *copy_of(const char *s) { return text_of((const uint8_t *)(s ? s : ""), s ? strlen(s) : 0); }

static inline void set_text(char **slot, char *owned) { free(*slot); *slot = owned; }

static inline char *origin_of(const char *url) {
    uint8_t out[4200];
    return text_of(out, (size_t)cn_webview_origin((const uint8_t *)url, strlen(url), out, sizeof out));
}

static inline bool allows(bool download, const char *url, const char *origin, const char *prefix) {
    return cn_webview_allows(download, (const uint8_t *)url, strlen(url), (const uint8_t *)origin, strlen(origin),
                             (const uint8_t *)prefix, strlen(prefix)) != 0;
}

#ifndef _WIN32
// A free path in `folder` for a download, or NULL. Only a missing entry is free: a dangling link is taken.
static inline char *download_path(const char *folder, const char *suggested) {
    for (uint64_t i = 0; i < 1000; i++) {
        uint8_t name[1024];
        size_t n = (size_t)cn_webview_download((const uint8_t *)suggested, strlen(suggested), i, name, sizeof name);
        if (!n) return NULL;
        size_t size = strlen(folder) + n + 2;
        char *path = malloc(size);
        if (!path) abort();
        snprintf(path, size, "%s/%.*s", folder, (int)n, name);
        struct stat s;
        if (lstat(path, &s) && errno == ENOENT) return path;
        free(path);
    }
    return NULL;
}
#endif

#define TEXT_ARG(name) const uint8_t *name, size_t name##_n

// `a` and `b` are owned.
static inline void push(Queue *q, uint32_t kind, uint32_t flags, uint64_t id, char *a, char *b) {
    if (q->closed) { free(a); free(b); return; }
    Event *e = calloc(1, sizeof *e);
    if (!e) abort();
    *e = (Event){ .kind = kind, .flags = flags, .id = id, .a = a, .b = b };
    if (kind == EV_POPUP) q->popups++;
    bool wake = !q->first;
    if (q->last) q->last->next = e; else q->first = e;
    q->last = e;
    if (wake) blood_ui_post_event(q->host, 1, 0, 0, 0);
}

static inline uint32_t queue_head(const Queue *q, EventHead *head) {
    const Event *e = q->first;
    if (!e) return 0;
    *head = (EventHead){ e->id, e->a ? strlen(e->a) : 0, e->b ? strlen(e->b) : 0, e->kind, e->flags };
    return 1;
}

static inline void queue_take(Queue *q, uint8_t *a, size_t a_n, uint8_t *b, size_t b_n) {
    Event *e = q->first;
    if (!e) return;
    if (a_n) memcpy(a, e->a, a_n);
    if (b_n) memcpy(b, e->b, b_n);
    if (e->kind == EV_POPUP) q->popups--;
    if (!(q->first = e->next)) q->last = NULL;
    free(e->a); free(e->b); free(e);
}

// Ends the queue; `close` gets the popups nobody took.
static inline void queue_close(Queue *q, void (*close)(uint64_t view)) {
    q->closed = true;
    for (Event *e = q->first, *next; e; e = next) {
        next = e->next;
        if (e->kind == EV_POPUP) close(e->id);
        free(e->a); free(e->b); free(e);
    }
    q->first = q->last = NULL;
}