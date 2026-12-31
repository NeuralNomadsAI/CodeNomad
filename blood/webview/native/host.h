// The contract between `native.blood` and the three hosts. A host holds one engine view per `View`,
// queues what happens to it, and wakes the window; Blood polls the queue and decides. Every function
// runs on the window's thread.
#pragma once
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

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
enum { F_OK = 1, F_BACK = 2, F_FORWARD = 4 };

typedef struct Event {
    struct Event *next;
    uint64_t id;
    char *a, *b;
    uint32_t kind, flags;
} Event;

typedef struct { uint64_t id, a_len, b_len; uint32_t kind, flags; } EventHead;

// `ui`'s own export: a tick makes the window's loop turn, so the application polls.
uint64_t blood_ui_post_event(uint64_t host, uint64_t kind, uint64_t mods, int64_t a, int64_t b);

// Policy, decided in Blood (`native.blood`). They hold no state.
uint32_t cn_webview_allows(uint32_t download, const uint8_t *url, size_t n, const uint8_t *origin, size_t on,
                           const uint8_t *prefix, size_t pn);
uint64_t cn_webview_origin(const uint8_t *url, size_t n, uint8_t *out, size_t cap);
void cn_webview_created(uint64_t view);
void cn_webview_attached(uint64_t view, const uint8_t *params, size_t n);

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
