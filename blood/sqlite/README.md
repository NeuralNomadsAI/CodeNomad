# cn.sqlite

The official SQLite C library, for databases that another program keeps open, such as OpenCode's.
Blood's `bsqlite` is not used for those.

```blood
Dep { name: "cn.sqlite", source: .Path { path: "../sqlite" }, caps: [], allow_ffi: true }
```

The program's root, or a test, provides `cn.sqlite.Sqlite`; functions say `needs { cn.sqlite.Sqlite }`.

```blood
let db = cn.sqlite.Db.open(path, .Read)?      // .Read, .Write (must exist) or .Create
defer db.close()
db.busy_timeout(1000)?                        // 5 s by default, as rusqlite
let names = db.all("SELECT name FROM t WHERE id > ?", [.Int(3)]) { row => row.text(0)? }?
let one = db.first("SELECT a, b FROM t", []) { row => (row.int(0)?, row.opt_text(1)?) }?
let changed = db.run("DELETE FROM t WHERE id = ?", [.Text(id.clone())])?
db.transaction(.Immediate) { let _ = db.run("INSERT INTO t VALUES (?)", [.Null])? }?
```

| rusqlite | here |
|---|---|
| `execute_batch`, `execute`, `query_row`, `query_row().optional()`, `query_map` | `exec`, `run`, `one`, `first`, `all` |
| `prepare`, `query`, `rows.next()` | `prepare`, `bind`, `step`; `finalize` with `defer` |
| `row.get::<Option<String>>`, `get_ref` | `opt_text`, `value`; `kind`, `size` and `bytes` do not copy or check more than asked |
| `QueryReturnedNoRows`, `InvalidColumnType` | `Error.NoRow`, `Error.Column` |
| `error.sqlite_error_code()` busy, locked, interrupted | `error.is_busy()`; `error.code()` for the others |
| `get_interrupt_handle` | `interrupter()`, a plain value usable from any thread, even after `close` |
| `progress_handler` used as a time limit | `limit(ms)`, `unlimited()`, `was_cut()` |
| `update_hook` | `record_changes(true)`, then `take_changes()` |
| `SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE` | `no_checkpoint_on_close()` |

- Reading a column as another type than the stored one fails, as in rusqlite; `real` also reads integers.
- Foreign keys are on by default, FTS5 and JSON are built in, extensions cannot be loaded and `file:`
  paths are plain paths.
- A connection belongs to one thread at a time. A call blocks its worker thread and does not lend its
  slot: run long reads where blocking is expected.

`vendor/` is the amalgamation of SQLite 3.55.0, unmodified, from
`https://www.sqlite.org/2026/sqlite-amalgamation-3550000.zip` (SHA3-256
`d1ae05ff834bde94ce8d795034d3727ea12fae09711b96703539ba580b824214`, as published). SHA-256 of `sqlite3.c`:
`d16663a4682aed21b2e595c68d94758b94c1efba655636093cf18f12b4c1df5a`; of `sqlite3.h`:
`40f64c4288bb9ec835d5f8926bfcbb610e715af625d4041a4d82beaaa3945ed6`.

The last test needs `bun`: a second process commits with a busy timeout of 0 while snapshots are read here.
