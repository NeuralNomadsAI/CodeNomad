# Measures: Blood beside Rust

Both applications under the same heavy use, measured from outside by the same tool. Lower is better, except frames per second. Two values are two runs.

## 500 conversations, one of 2,000 messages

1 January 2027. Blood: `aed257c252`, Blood 0.0.28, release build. Rust: the published pre-release `v2.1.2-dev-20261231-014536-bfea9f69`. A conversation of 2,000 messages with long code and 300 tool calls (4.3 MB), 500 conversations in the list, ten tabs.

This says nothing about a project of 19,000 sessions and 212 worktrees, the size a year of real use reaches.

| | Blood | Rust |
| --- | --- | --- |
| Process to window, ms | 464 / 471 | **186 / 189** |
| Process to a complete sign-in screen, ms | 565 / 625 | **252 / 291** |
| Password to the complete screen with its tabs, ms | 1,491 / 1,358 | **561 / 639** |
| Open the heavy conversation: first change, ms | **57 / 68** | 157 / 94 |
| Open the heavy conversation: complete, ms | **161 / 169** | 1,008 / 1,031 |
| Scroll it up, fast: gap between frames, median, ms | 10.1 / 9.9 | 9.1 / 11.4 |
| the same, 95th percentile | **17.2 / 17.0** | 30.2 / 37.6 |
| the same, worst | **37 / 32** | 72 / 69 |
| Scroll the list of 500, frames per second | **186 / 172** | 32 / 23 |
| Typing: key to frame, median and worst, ms | **4.3, 6.6 / 5.2, 11.3** | 28.3, 42.2 / 31.5, 43.9 |
| Typing, % of a core | **8 / 12** | 38 / 42 |
| A long answer streaming, % of a core | **6 / 10** | 96 / 46 |
| the same while scrolling: gap, 95th percentile, ms | **17.2 / 17.6** | 36.5 / 44.4 |
| At rest, heavy conversation open, % of a core | 0.62 / 0.62 | **0.42 / 0.31** |
| At rest after the answer, % of a core | **0.16 / 0.16** | 0.23 / 0.70 |
| Memory on the sign-in screen, MB private | 221 / 221 | **183 / 190** |
| Memory, ten tabs, MB private | 254 / 255 | **201 / 203** |
| Memory, heavy conversation open, MB private | 282 / 282 | **206 / 203** |
| the same, MB in RAM | **179 / 179** | 196 / 195 |
| Memory after 15, 30, 45 and 60 minutes replayed, MB private | none: Blood ended at minute 6 | 273, 290, 320, 338 |

- **Blood ended by itself** at minute 6 of the hour replayed, twice: it drew a table before laying it out. Fixed in `f5c7383db2`; the hour has not been replayed since.
- **Start**: a `ui` window with one word takes 342 ms to appear, the application 351 in the same test without a profile. Nearly all of it is the toolkit and the graphics driver. That window takes 140 MB private, the application's sign-in screen 213.

## Method

`tools/heavy.ps1 -App EXE -Server EXE [-Rust]` builds an isolated profile with `tools/try.ps1`, fills it with invented content (`tools/heavy-fill.mjs`, always the same) and drives the window, 1400 by 900. `tools/heavy-meter.cs` posts the input, reads the pixels to know when a screen stops changing, and times frames with a breakpoint on the graphics card's `Present`. Both applications talk to the same Rust server and OpenCode 2.6.7. Start and opening are medians of five launches; the heavy conversation is opened cold.

## Limits

- The window is on a hidden desktop and the breakpoint slows each frame, the same for both. Compare the columns; do not read the values as what a user feels.
- i9-14900KF, RTX 5080, Windows 11, shared with the builds of other agents: differences under about 20 % mean nothing.
- "Password to the complete screen" does not do quite the same work: Blood opened its ten tabs anew, Rust put them back. Blood's password is typed, Rust's is filled in.
- Rust shows more in the same place: wrapped code, an open diff, and open sections in the Status panel.
- An hour replayed is sixty rounds of opening, scrolling and sending at full speed, not an hour on the clock.
- Windows only.
