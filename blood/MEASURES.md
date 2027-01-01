# Measures: Blood beside Rust

Both applications under the same heavy use, measured from outside by the same tool, on content invented for it. Bold is the better one where the difference is more than a fifth.

Rust is the published pre-release `v2.1.2-dev-20261231-014536-bfea9f69`. Blood is a release build made with Blood 0.0.28.

## A project of 19,197 sessions

18,893 of them are subagents, in 212 worktrees; ten tabs, and a conversation of 2,000 messages. 1 January 2027, one run each, nothing else building. Blood is `109ee41cab`, **before** `b5e1b93ac2`, which is meant to end the freeze: the same run on a build that has it is still to be made.

| | Blood before the fix | Rust |
| --- | --- | --- |
| Process to window, ms | 222 | **63** |
| Password to the complete screen, ms | 916 | 706 |
| Longest time without an answer after it, ms | 15,520 | **24** |
| Open the heavy conversation: first change, ms | 294 | **74** |
| the same, complete, ms | **651** | 1,559 |
| the same, longest without an answer, ms | 307 | **46** |
| Scroll the list: frames per second | 84 | **162** |
| the same, longest gap between frames, ms | 706 | **25** |
| Typing: key to frame, median and worst, ms | **2.5, 5.2** | 7.9, 13.8 |
| At rest after an answer, % of a core | 1.95 | **0.47** |
| Memory, heavy conversation open, MB private (in RAM) | 317 (210) | **228** (218) |
| Longest without an answer in 60 minutes replayed, ms | not run | 63 |
| Memory after 60 minutes replayed, MB private (in RAM) | not run | 351 (345) |

## 500 conversations

Ten tabs and the same conversation of 2,000 messages, with long code and 300 tool calls (4.3 MB). 1 January 2027, one run each, nothing else building. Blood is `109ee41cab`.

| | Blood | Rust |
| --- | --- | --- |
| Process to window, ms | 254 | **53** |
| Process to a complete sign-in screen, ms | 301 | **117** |
| Password to the complete screen with its tabs, ms | 224 | 276 |
| Longest time without an answer after it, ms | **6** | 34 |
| Open the heavy conversation: first change, ms | **28** | 51 |
| the same, complete, ms | **64** | 791 |
| Scroll it, fast: frames per second, up and down | 111, 117 | **239, 242** |
| the same: gap between frames, median and 95th percentile, ms | 10.2, 16.5 | **4.1, 8.7** |
| the same: input to frame, worst, ms | **8** | 17 |
| the same: % of a core | **32** | 60 |
| Scroll the list: frames per second | **244** | 178 |
| the same: % of a core | **15** | 78 |
| Typing: key to frame, median and worst, ms | **2.1, 3.5** | 7.1, 11.5 |
| A long answer streaming: frames per second | 13 | **104** |
| the same: % of a core | **2.5** | 98 |
| At rest, % of a core: conversation open, after the answer | 0, 0.16 | 0.21, 0 |
| Memory on the sign-in screen, MB private (in RAM) | 220 (171) | 183 (183) |
| Memory, ten tabs | 271 (189) | **202** (218) |
| Memory, heavy conversation open | 285 (180) | **205** (193) |
| Memory after 15, 30, 45, 60 minutes replayed, private | 341, 355, 370, 373 | 279, 306, 313, 334 |
| the same, in RAM | **207, 216, 228, 233** | 273, 300, 306, 327 |
| Twenty seconds later, private (in RAM) | 375 (**233**) | **288** (282) |
| Longest time without an answer in those 60 minutes, ms | **8** | 47 |

## What they led to

- Blood ended by itself at minute 6 of the hour, on `aed257c252`: it drew a table before laying it out. Fixed in `f5c7383db2`; the whole hour passes since.
- Start: a `ui` window with one word takes as long to appear as the application, 342 and 351 ms on a busy machine. What Blood loses there is the toolkit's.

## Method

`tools/heavy.ps1 -App EXE -Server EXE [-Rust] [-Large]` builds an isolated profile with `tools/try.ps1`, fills it with `tools/heavy-fill.mjs`, always the same, and drives the window, 1400 by 900. `tools/heavy-meter.cs` posts the input, reads the pixels to know when a screen stops changing, asks the window every 20 ms whether it answers, and times frames with a breakpoint on the graphics card's `Present`. Both applications talk to the same Rust server and OpenCode 2.6.7. Start and opening are medians of five launches; the heavy conversation is opened cold.

## Limits

- **Measure only when nothing builds.** The first figures, landed in `53b46e22ae`, shared the machine with other builds and are withdrawn: Rust scrolled at 82 frames per second there and at 239 here.
- One run of each: a difference under a fifth means nothing.
- The window is on a hidden desktop and the breakpoint slows each frame, the same for both. Compare the columns; they are not what a user feels.
- "Password to the complete screen" ends when the picture stops changing. A window that no longer answers does not change either: read it with the line under it.
- i9-14900KF, RTX 5080, a screen at 240 Hz, Windows 11. No other system.
- Rust shows more in the same place: wrapped code, an open diff, and open sections in the Status panel. Blood's password is typed, Rust's is filled in.
- An hour replayed is sixty rounds of opening, scrolling and sending at full speed, not an hour on the clock. The invented subagents hold two messages each, and the worktrees one file.
