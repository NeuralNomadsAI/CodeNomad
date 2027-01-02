# Gaps: tests that run again

- A test that links C is never reused from another folder: the verdict key holds each C file's identity on disk and its modification time, so a copy, a new worktree or a touched file runs it again. No setting changes that (anomalyco/blood issue 6522 asks for reuse across checkouts; for this cause: https://github.com/anomalyco/blood/issues/15555). A test of a package that only depends on one linking C is no better off. Blood 0.0.30, smallest reproduction: run `blood test` in two copies of this package and compare the file names under each store's `k2-verdicts`; then set a later time on `c.c` alone.

  ```
  // package.blood
  Package { name: "vk"  ffi: Ffi { symbols: ["vk_*"]  common: Link { c_sources: ["c.c"] } } }
  // c.c
  #include <stdint.h>
  uint64_t vk_one(void) { return 1; }
  // lib.blood
  namespace vk
  test "target" { assert std.os.windows() || std.os.linux() }
  ```

- The theme tests also get other keys in another folder, although their C files are the shared package cache's. The cause is not found.
- A test that sends input to a `ui.Scene` is never reused, even with no window: something `input_with` reaches reads the process (`std.sync.next_unique_id()` is one such read, issue 3015). Blood does not say which (issue 9721).
