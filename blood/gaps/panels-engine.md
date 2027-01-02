# Panel engine

Panels run on PsychoScript, the `ps` package of our Blood fork, as in the Rust application. What its JavaScript lacks is in `panels/README.md`.

Release build on Windows, in ms, for the example, Notes and Design panels:

| | QuickJS | PsychoScript |
|---|---|---|
| First opening | 49-54 / 55-60 / 88-98 | 8.8-9.6 / 4.1-6.3 / 8.7-9.0 |
| Next openings | 48-49 / 56-59 / 88-98 | 2.0-2.2 / 3.4-3.5 / 6.7-7.2 |
| First drawing | 1.5 / 0.15 / 0.2 | 0.7-0.8 / 0.14-0.18 / 0.35 |
| One event, redrawn | 0.45 / 0.12 / 0.22 | 0.43-0.51 / 0.11 / 0.19-0.21 |
| Memory of the script, KB | 285 / 328 / 466 | 129 / 190 / 467 |
| The timing program, MB | 2.1 | 4.0 |
| The application, MB | 23.4 | 24.5 |
| Cold build of `cn.panels.preview`, processor s | 39-45 | 106-109 |
| The same after changing one line, processor s | 6 | 11 |

- A 500-element panel takes about 7 ms to answer an event and be drawn again. What is left is the interpreter itself, a few percent in each of many places: going further means compiling scripts or redrawing only what changed, a rewrite of either.

Blood 0.0.30 keeps the verdict of 2 of the 22 panel tests and runs the others each time: it classes `ps.ps_lower_esm_to_cjs` and `ps.rt_session_start` as touching the machine when `ps` is a fetched package, and as cacheable when the same tests run in the fork.

To report to PsychoScript, each a commit of `030/psychoscript` with its test:

- With a heap limit, `Object.assign`, spreads, `Array.from`, `Object.keys` and `split` walk the whole heap at each call.
- A session never collects garbage between its calls, and measures its whole heap after each.
- A loop that builds large strings or arrays passes its time limit several times over: the clock is read by instruction count only.
- A function nested in another reads the outer one's `arguments`.
- Lowering `import` and `export` shifts line numbers.
