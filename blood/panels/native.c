/* One QuickJS runtime behind a message pipe: text in, text out. The script side is js/prelude.js; nothing
   here gives a script a file, a socket, a process or a clock it could block on. */
#include "vendor/quickjs.h"
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#if defined(_WIN32)
#include <windows.h>
static uint64_t now_ms(void) { return GetTickCount64(); }
#else
#include <time.h>
static uint64_t now_ms(void) { struct timespec t; clock_gettime(CLOCK_MONOTONIC, &t); return (uint64_t)t.tv_sec * 1000 + (uint64_t)t.tv_nsec / 1000000; }
#endif

static const char prelude[] = {
#embed "js/prelude.js" suffix(, 0)
};
static const char rune[] = {
#embed "vendor/rune.js" suffix(, 0)
};
static const char sucrase[] = {
#embed "vendor/sucrase.js" suffix(, 0)
};

typedef struct { JSRuntime *rt; JSContext *cx; JSValue enter, flush; uint64_t until; int late; char *out; size_t len; } Vm;

static int tick(JSContext *cx, void *p) { Vm *v = p; (void)cx; if (now_ms() < v->until) return 0; v->late = 1; return 1; }

static void keep(Vm *v, const char *s, size_t n) {
    char *b = malloc(n + 1);
    free(v->out); v->out = b; v->len = b ? n : 0;
    if (b) { memcpy(b, s, n); b[n] = 0; }
}

static void keep_value(Vm *v, JSValueConst x) {
    size_t n; const char *s = JS_ToCStringLen(v->cx, &n, x);
    if (s) { keep(v, s, n); JS_FreeCString(v->cx, s); } else { JS_FreeValue(v->cx, JS_GetException(v->cx)); keep(v, "error", 5); }
}

/* The pending exception as "message\nstack". */
static void keep_error(Vm *v) {
    JSValue e = JS_GetException(v->cx);
    if (v->late) { keep(v, "the script ran too long", 23); JS_FreeValue(v->cx, e); return; }
    v->until = now_ms() + 50;
    keep_value(v, e);
    JSValue st = JS_IsObject(e) ? JS_GetPropertyStr(v->cx, e, "stack") : JS_UNDEFINED;
    if (JS_IsString(st)) {
        size_t n; const char *s = JS_ToCStringLen(v->cx, &n, st);
        char *b = s ? realloc(v->out, v->len + n + 2) : NULL;
        if (b) { b[v->len] = '\n'; memcpy(b + v->len + 1, s, n); v->out = b; v->len += n + 1; b[v->len] = 0; }
        if (s) JS_FreeCString(v->cx, s);
    } else if (JS_IsException(st)) JS_FreeValue(v->cx, JS_GetException(v->cx));
    JS_FreeValue(v->cx, st); JS_FreeValue(v->cx, e);
}

/* compile(name, source): the module's function, with the author's line numbers. */
static JSValue compile(JSContext *cx, JSValueConst self, int argc, JSValueConst *argv) {
    static const char head[] = "(function (require, module, exports, __rune_jsx, __rune_frag) {", tail[] = "\n})";
    (void)self; (void)argc;
    size_t n; const char *name = JS_ToCString(cx, argv[0]), *src = JS_ToCStringLen(cx, &n, argv[1]);
    char *b = name && src ? js_malloc(cx, sizeof head + n + sizeof tail) : NULL;
    JSValue f = JS_EXCEPTION;
    if (b) {
        memcpy(b, head, sizeof head - 1); memcpy(b + sizeof head - 1, src, n); memcpy(b + sizeof head - 1 + n, tail, sizeof tail);
        f = JS_Eval(cx, b, sizeof head - 1 + n + sizeof tail - 1, name, JS_EVAL_TYPE_GLOBAL);
        js_free(cx, b);
    }
    if (name) JS_FreeCString(cx, name);
    if (src) JS_FreeCString(cx, src);
    return f;
}

void cn_js_close(uint64_t h) {
    Vm *v = (Vm *)(uintptr_t)h;
    if (!v) return;
    if (v->cx) { JS_FreeValue(v->cx, v->enter); JS_FreeValue(v->cx, v->flush); JS_FreeContext(v->cx); }
    if (v->rt) JS_FreeRuntime(v->rt);
    free(v->out); free(v);
}

/* kind 0 runs panels, kind 1 turns TypeScript and JSX into plain JavaScript. */
uint64_t cn_js_open(uint32_t kind, uint64_t memory) {
    Vm *v = calloc(1, sizeof *v);
    if (!v) return 0;
    v->enter = v->flush = JS_UNDEFINED;
    if (!(v->rt = JS_NewRuntime()) || !(v->cx = JS_NewContext(v->rt))) { cn_js_close((uintptr_t)v); return 0; }
    JS_SetMemoryLimit(v->rt, memory); JS_SetMaxStackSize(v->rt, 512 * 1024); JS_SetInterruptHandler(v->rt, tick, v);
    v->until = now_ms() + 5000;
    JSValue f = kind ? JS_Eval(v->cx, sucrase, sizeof sucrase - 1, "sucrase.js", JS_EVAL_TYPE_GLOBAL) : JS_Eval(v->cx, prelude, sizeof prelude - 1, "codenomad", JS_EVAL_TYPE_GLOBAL);
    if (!kind && JS_IsFunction(v->cx, f)) {
        JSValue in[2] = { JS_NewCFunction(v->cx, compile, "compile", 2), JS_NewStringLen(v->cx, rune, sizeof rune - 1) };
        JSValue pair = JS_Call(v->cx, f, JS_UNDEFINED, 2, (JSValueConst *)in);
        v->enter = JS_GetPropertyStr(v->cx, pair, "enter"); v->flush = JS_GetPropertyStr(v->cx, pair, "flush");
        JS_FreeValue(v->cx, in[0]); JS_FreeValue(v->cx, in[1]); JS_FreeValue(v->cx, pair);
    } else if (kind) {
        JSValue g = JS_GetGlobalObject(v->cx);
        v->enter = JS_GetPropertyStr(v->cx, g, "__transform");
        JS_FreeValue(v->cx, g);
    }
    JS_FreeValue(v->cx, f);
    if (!JS_IsFunction(v->cx, v->enter)) { cn_js_close((uintptr_t)v); return 0; }
    return (uintptr_t)v;
}

/* Calls enter(a, b), runs what it left to run, then answers flush(error). 0 when it went well, else the text is an error. */
int32_t cn_js_enter(uint64_t h, const uint8_t *a, size_t an, const uint8_t *b, size_t bn, uint32_t budget_ms) {
    Vm *v = (Vm *)(uintptr_t)h;
    JS_UpdateStackTop(v->rt);
    v->late = 0; v->until = now_ms() + budget_ms;
    JSValue in[2] = { JS_NewStringLen(v->cx, (const char *)a, an), JS_NewStringLen(v->cx, (const char *)b, bn) };
    JSValue r = JS_Call(v->cx, v->enter, JS_UNDEFINED, 2, (JSValueConst *)in);
    int bad = JS_IsException(r);
    if (bad) keep_error(v);
    for (int i = 0; i < 2; i++) JS_FreeValue(v->cx, in[i]);
    if (JS_IsUndefined(v->flush)) { if (!bad) keep_value(v, r); JS_FreeValue(v->cx, r); return bad; }
    JS_FreeValue(v->cx, r);
    JSContext *cx;
    while (!v->late && JS_IsJobPending(v->rt))
        if (JS_ExecutePendingJob(v->rt, &cx) < 0 && !bad) { bad = 1; keep_error(v); }
    v->late = 0; v->until = now_ms() + budget_ms;
    JSValue why = bad ? JS_NewStringLen(v->cx, v->out, v->len) : JS_UNDEFINED;
    r = JS_Call(v->cx, v->flush, JS_UNDEFINED, 1, (JSValueConst *)&why);
    JS_FreeValue(v->cx, why);
    bad = JS_IsException(r);
    if (bad) keep_error(v); else keep_value(v, r);
    JS_FreeValue(v->cx, r);
    return bad;
}

uint64_t cn_js_len(uint64_t h) { return ((Vm *)(uintptr_t)h)->len; }
void cn_js_read(uint64_t h, uint8_t *out, size_t n) { Vm *v = (Vm *)(uintptr_t)h; memcpy(out, v->out, n < v->len ? n : v->len); }
uint64_t cn_js_memory(uint64_t h) { JSMemoryUsage m; JS_ComputeMemoryUsage(((Vm *)(uintptr_t)h)->rt, &m); return (uint64_t)m.memory_used_size; }
