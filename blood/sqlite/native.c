// SQLite for cn.sqlite: lengths instead of NUL-terminated strings, copies instead of borrowed
// pointers, and an interrupt that is safe once the connection is closed.
#define _POSIX_C_SOURCE 200809L // clock_gettime
#include "vendor/sqlite3.h"
#include <stdbool.h>
#include <stdint.h>
#include <string.h>
#ifdef _WIN32
#include <windows.h>
static uint64_t now_ms(void) { return GetTickCount64(); }
#else
#include <time.h>
static uint64_t now_ms(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (uint64_t)t.tv_sec * 1000 + (uint64_t)t.tv_nsec / 1000000;
}
#endif

typedef struct change {
    struct change *next;
    int64_t rowid;
    int op;
    char table[];
} change;

typedef struct cn_db {
    sqlite3 *db;
    struct cn_db *next; // The open connections, under `open_lock`.
    uint64_t id;
    uint64_t deadline;
    bool cut;
    change *first, *last;
} cn_db;

static cn_db *open_list;
static uint64_t last_id;
static sqlite3_mutex *open_lock(void) { return sqlite3_mutex_alloc(SQLITE_MUTEX_STATIC_APP1); }

static void forget_changes(cn_db *c) {
    while (c->first) {
        change *next = c->first->next;
        sqlite3_free(c->first);
        c->first = next;
    }
    c->last = NULL;
}

int32_t cn_sqlite_open(const uint8_t *path, size_t len, int32_t flags, uint64_t *out) {
    *out = 0;
    if (memchr(path, 0, len)) return SQLITE_CANTOPEN;
    int ready = sqlite3_initialize();
    if (ready) return ready;
    char *name = sqlite3_malloc64(len + 1);
    cn_db *c = sqlite3_malloc64(sizeof *c);
    if (!name || !c) {
        sqlite3_free(name);
        sqlite3_free(c);
        return SQLITE_NOMEM;
    }
    memcpy(name, path, len);
    name[len] = 0;
    memset(c, 0, sizeof *c);
    int rc = sqlite3_open_v2(name, &c->db, flags | SQLITE_OPEN_NOMUTEX | SQLITE_OPEN_EXRESCODE, NULL);
    sqlite3_free(name);
    if (!c->db) {
        sqlite3_free(c);
        return rc ? rc : SQLITE_NOMEM;
    }
    sqlite3_mutex_enter(open_lock());
    c->id = ++last_id;
    c->next = open_list;
    open_list = c;
    sqlite3_mutex_leave(open_lock());
    // Returned even when `rc` is an error, for its message; the caller closes it.
    if (!rc) rc = sqlite3_busy_timeout(c->db, 5000);
    *out = (uint64_t)(uintptr_t)c;
    return rc;
}

void cn_sqlite_close(cn_db *c) {
    sqlite3_mutex_enter(open_lock());
    cn_db **at = &open_list;
    while (*at != c) at = &(*at)->next;
    *at = c->next;
    sqlite3_mutex_leave(open_lock());
    // Statements still open keep the connection until they are finalized.
    sqlite3_progress_handler(c->db, 0, NULL, NULL);
    sqlite3_update_hook(c->db, NULL, NULL);
    forget_changes(c);
    sqlite3_close_v2(c->db);
    sqlite3_free(c);
}

uint64_t cn_sqlite_message(cn_db *c, uint8_t *out, size_t cap) {
    const char *text = sqlite3_errmsg(c->db);
    size_t len = strlen(text);
    if (len > cap) len = cap;
    memcpy(out, text, len);
    return len;
}

int32_t cn_sqlite_exec(cn_db *c, const uint8_t *sql, size_t len) {
    char *text = sqlite3_malloc64(len + 1);
    if (!text) return SQLITE_NOMEM;
    memcpy(text, sql, len);
    text[len] = 0;
    int rc = sqlite3_exec(c->db, text, NULL, NULL, NULL);
    sqlite3_free(text);
    return rc;
}

int32_t cn_sqlite_busy_timeout(cn_db *c, uint32_t ms) {
    return sqlite3_busy_timeout(c->db, ms > INT32_MAX ? INT32_MAX : (int)ms);
}

int32_t cn_sqlite_no_checkpoint_on_close(cn_db *c) {
    return sqlite3_db_config(c->db, SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, 1, NULL);
}

bool cn_sqlite_autocommit(cn_db *c) { return sqlite3_get_autocommit(c->db); }
int64_t cn_sqlite_changes(cn_db *c) { return sqlite3_changes64(c->db); }
int64_t cn_sqlite_last_rowid(cn_db *c) { return sqlite3_last_insert_rowid(c->db); }

static int over(void *p) {
    cn_db *c = p;
    if (now_ms() < c->deadline) return 0;
    c->cut = true;
    return 1;
}

void cn_sqlite_limit(cn_db *c, bool on, uint64_t ms) {
    c->deadline = now_ms() + ms;
    if (on) c->cut = false;
    sqlite3_progress_handler(c->db, on ? 1000 : 0, on ? over : NULL, c);
}

bool cn_sqlite_was_cut(cn_db *c) { return c->cut; }

uint64_t cn_sqlite_id(cn_db *c) { return c->id; }

void cn_sqlite_interrupt(uint64_t id) {
    sqlite3_mutex_enter(open_lock());
    cn_db *c = open_list;
    while (c && c->id != id) c = c->next;
    if (c) sqlite3_interrupt(c->db);
    sqlite3_mutex_leave(open_lock());
}

static void changed(void *p, int op, const char *schema, const char *table, sqlite3_int64 rowid) {
    (void)schema;
    cn_db *c = p;
    size_t len = strlen(table) + 1;
    change *n = sqlite3_malloc64(sizeof *n + len);
    if (!n) return;
    n->next = NULL;
    n->rowid = rowid;
    n->op = op;
    memcpy(n->table, table, len);
    if (c->last) c->last->next = n;
    else c->first = n;
    c->last = n;
}

void cn_sqlite_record_changes(cn_db *c, bool on) {
    forget_changes(c);
    sqlite3_update_hook(c->db, on ? changed : NULL, c);
}

// The oldest recorded change: its operation, or 0 when none is left. A name longer than `out` leaves
// it in place, with the length needed.
int32_t cn_sqlite_next_change(cn_db *c, int64_t *rowid, uint8_t *out, size_t cap, uint64_t *len) {
    change *n = c->first;
    if (!n) return 0;
    *len = strlen(n->table);
    *rowid = n->rowid;
    int op = n->op;
    if (*len > cap) return op;
    memcpy(out, n->table, *len);
    c->first = n->next;
    if (!c->first) c->last = NULL;
    sqlite3_free(n);
    return op;
}

int32_t cn_sqlite_prepare(cn_db *c, const uint8_t *sql, size_t len, uint64_t *out) {
    *out = 0;
    if (len > INT32_MAX) return SQLITE_TOOBIG;
    sqlite3_stmt *stmt = NULL, *more = NULL;
    const char *tail = NULL;
    int rc = sqlite3_prepare_v2(c->db, (const char *)sql, (int)len, &stmt, &tail);
    if (rc) return rc;
    size_t used = (size_t)(tail - (const char *)sql);
    if (used < len) rc = sqlite3_prepare_v2(c->db, tail, (int)(len - used), &more, NULL);
    // Nothing to run, or a second statement that would be silently ignored.
    if (!stmt || rc || more) {
        sqlite3_finalize(more);
        sqlite3_finalize(stmt);
        return rc ? rc : SQLITE_MISUSE;
    }
    *out = (uint64_t)(uintptr_t)stmt;
    return SQLITE_OK;
}

void cn_sqlite_finalize(sqlite3_stmt *s) { sqlite3_finalize(s); }

int32_t cn_sqlite_reset(sqlite3_stmt *s) {
    sqlite3_reset(s); // Repeats the error of the last step, already reported.
    return sqlite3_clear_bindings(s);
}

int32_t cn_sqlite_step(sqlite3_stmt *s) { return sqlite3_step(s); }
uint32_t cn_sqlite_params(sqlite3_stmt *s) { return (uint32_t)sqlite3_bind_parameter_count(s); }
bool cn_sqlite_readonly(sqlite3_stmt *s) { return sqlite3_stmt_readonly(s); }
int32_t cn_sqlite_bind_null(sqlite3_stmt *s, int32_t i) { return sqlite3_bind_null(s, i); }
int32_t cn_sqlite_bind_int(sqlite3_stmt *s, int32_t i, int64_t v) { return sqlite3_bind_int64(s, i, v); }
int32_t cn_sqlite_bind_real(sqlite3_stmt *s, int32_t i, double v) { return sqlite3_bind_double(s, i, v); }

// An empty slice may be NULL, which SQLite would bind as NULL.
int32_t cn_sqlite_bind_text(sqlite3_stmt *s, int32_t i, const uint8_t *v, size_t len) {
    return sqlite3_bind_text64(s, i, len ? (const char *)v : "", len, SQLITE_TRANSIENT, SQLITE_UTF8);
}

int32_t cn_sqlite_bind_blob(sqlite3_stmt *s, int32_t i, const uint8_t *v, size_t len) {
    return sqlite3_bind_blob64(s, i, len ? (const void *)v : "", len, SQLITE_TRANSIENT);
}

uint32_t cn_sqlite_columns(sqlite3_stmt *s) { return (uint32_t)sqlite3_column_count(s); }
// Columns of the current row, 0 without one.
uint32_t cn_sqlite_row_width(sqlite3_stmt *s) { return (uint32_t)sqlite3_data_count(s); }
int32_t cn_sqlite_kind(sqlite3_stmt *s, int32_t i) { return sqlite3_column_type(s, i); }
int64_t cn_sqlite_int(sqlite3_stmt *s, int32_t i) { return sqlite3_column_int64(s, i); }
double cn_sqlite_real(sqlite3_stmt *s, int32_t i) { return sqlite3_column_double(s, i); }

// `column_text` first: a database in UTF-16 is converted before its size is known.
static const void *bytes(sqlite3_stmt *s, int32_t i) {
    return sqlite3_column_type(s, i) == SQLITE_TEXT ? sqlite3_column_text(s, i) : sqlite3_column_blob(s, i);
}

uint64_t cn_sqlite_size(sqlite3_stmt *s, int32_t i) {
    bytes(s, i);
    return (uint64_t)sqlite3_column_bytes(s, i);
}

void cn_sqlite_copy(sqlite3_stmt *s, int32_t i, uint8_t *out, size_t len) {
    const void *from = bytes(s, i);
    if (from && len) memcpy(out, from, len);
}

uint64_t cn_sqlite_name(sqlite3_stmt *s, int32_t i, uint8_t *out, size_t cap) {
    const char *name = sqlite3_column_name(s, i);
    size_t len = name ? strlen(name) : 0;
    if (len <= cap) memcpy(out, name ? name : "", len);
    return len;
}
