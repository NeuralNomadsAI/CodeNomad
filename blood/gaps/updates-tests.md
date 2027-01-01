# Updates and builds: limits of Blood

- An unchanged second `test server` still takes about 320 s (v0.0.28, 899 tests, 318 reused). Above 512 tests a package is cut into one cohort per folder, and cohorts run one after another: 123 s of test running, each folder paying its longest test, 74 s of linking, 48 s of emit with 8743 hits and no miss. Seen with `test server --self-profile`, whose stage times add up to its wall time. `test app`: 194 s, of which emit 50 s (5048 hits, no miss) and check 39 s.
