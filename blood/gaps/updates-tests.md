# Updates and builds: limits of Blood

- An unchanged second `test server` still takes about 320 s (measured on v0.0.28; 0.0.30 cuts the same way, 899 tests, 318 reused). Above 512 tests a package is cut into one cohort per folder, and cohorts run one after another: 123 s of test running, each folder paying its longest test, 74 s of linking, 48 s of emit with 8743 hits and no miss. Seen with `test server --self-profile`, whose stage times add up to its wall time. `test app`: 194 s, of which emit 50 s (5048 hits, no miss) and check 39 s.

Reproduction of the sequential cohorts: a package whose `a\` and `b\` folders each hold 300 trivial tests and one `provide { std.sys.Host } { std.sys.Clock.sleep(std.time.seconds(2)) }` test; run `blood test . --self-profile` twice. The second run executes the two sleeping tests, and `test_run` has 2 calls taking 4.2 s, not 2 s. A copy is in `R:\cn-blood\vcprobe\v\cohorts`. The emit cost with every hit shows only at size (166 ms here).
