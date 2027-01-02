# Measures: Blood beside Rust

Both applications under the same heavy use, measured from outside by the same tool, on content invented for it. Bold is the better one where the difference is more than a fifth.

Rust is the published pre-release `v2.1.2-dev-20261231-014536-bfea9f69`. Blood is a release build made with Blood 0.0.28.

## A project of 19,197 sessions

18,893 of them are subagents, in 212 worktrees; ten tabs, and a conversation of 2,000 messages. 1 January 2027, 16:30 to 16:53, one after the other, no build running but a third of the processor taken by other programs. Blood is `38732b99bf` (so with `b5e1b93ac2` and `4194047951`) and the glide of the wheel in the conversation, not landed yet.

The opening and the first two memory lines are newer: same day, 20:30, the processor at 54 %, with the branches `fast-start` and `glyph-memory` of our fork of Blood. Before them, the window was seen after 687 ms and complete after 726 in that same run (about 250 and 300 on a quiet machine), and ten tabs took 307 MB.

| | Blood | Rust |
| --- | --- | --- |
| Process to a window that can be seen, ms | 109 | 113 |
| Process to a complete sign-in screen, ms | 170 | 198 |
| Password to the complete screen, ms | 1,161 | **836** |
| Then until the application rests, s | 11.3 | **5.5** |
| Longest time without an answer meanwhile, ms | **10** | 34 |
| Open the heavy conversation: first change, ms | **35** | 62 |
| the same, complete, ms | **82** | 946 |
| the same, longest without an answer, ms | **6** | 54 |
| Scroll it, fast: frames per second, up and down | 94, 93 | **210, 191** |
| the same: gap between frames, median and 95th percentile, ms | 9.9, 18.9 | **4.2, 11.5** |
| Scroll the list: frames per second | **226** | 85 |
| the same: % of a core | **50** | 96 |
| Typing: key to frame, median and worst, ms | **3.1, 7.4** | 9.2, 15.8 |
| A long answer streaming: frames per second | 13 | **60** |
| the same: % of a core | **5** | 97 |
| At rest, % of a core: conversation open, after the answer | 0, 0.39 | 0.21, 1.02 |
| Memory on the sign-in screen, MB private (in RAM) | 193 (**130**) | 183 (185) |
| Memory, ten tabs | 281 (**172**) | **221** (237) |
| Memory, heavy conversation open | 325 (208) | **227** (218) |
| Memory after 15, 30, 45, 60 minutes replayed, private | 413, 423, 435, 441 | 309, 350, 367, 392 |
| the same, in RAM | **242, 251, 262, 268** | 303, 342, 360, 384 |
| Twenty seconds later, private (in RAM) | 442 (**269**) | 365 (356) |
| Longest time without an answer in those 60 minutes, ms | **26** | 99 |

Before `b5e1b93ac2`, on `109ee41cab`, the window did not answer for 15.5 seconds after the password, 0.3 on opening a conversation, and the list stopped for 0.7 while scrolled.

## 500 conversations

Ten tabs and the same conversation of 2,000 messages, with long code and 300 tool calls (4.3 MB). 1 January 2027, one run each, nothing else building. Blood is `109ee41cab`, before our fork: its private memory is about 25 MB lower since.

| | Blood | Rust |
| --- | --- | --- |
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

## Each train of the fork

The release application without, then with the branches merged together in the fork, on the same commit: `tools/heavy.ps1 -Minutes 0`, the project of 500 conversations. The machine is never quite free, so times are left out and a difference under a fifth means nothing. Graphics and text in Blood beside the C they replace, picture by picture: `gaps/ui-native.md`.

| Train | Size, MB | At rest, % of a core: conversation open, after the answer | A long answer streaming, % of a core | Memory with the heavy conversation, MB private (in RAM) | Handles then |
| --- | --- | --- | --- | --- | --- |
| 1, `da403c27e1`: graphics in Blood, own TLS, arrow-reserve, cursor | 23.00 → 22.27 | 0.31, 0.39 → 0.42, 0.47 | 27 → 28 | 279 (152) → 272 (148) | 698 → 696 |
## What they led to

- Blood ended by itself at minute 6 of the hour, on `aed257c252`: it drew a table before laying it out. Fixed in `f5c7383db2`; the whole hour passes since.
- The opening: `ui` showed nothing until the graphics card's driver had made its device, 230 to 330 ms here. It now draws its first pictures on the processor and moves to the card when it is ready. The move changes no pixel by more than 6 levels of 255.
- Private memory: `ui` kept four full-size copies of its glyph pages, 40 MB; it now keeps what they hold.

## Where the private memory goes

Blood takes 60 MB more than Rust with ten tabs, and 65 MB less in RAM.

- The card's driver: about 77 MB, which drawing on the processor would save.
- `ui`: the buffers of a scene, about 30 MB. They double at each power of two of elements.
- `std`: each thread commits 2.2 MB on Windows and uses 40 KB of it . Ten tabs hold about 25 of Blood's threads at rest, so about 55 MB. The others, 15 at rest and up to 44 in the first two minutes, are the card's driver and Windows.
- `std`: 8 MB from the first string passed to C.

Blood's threads with ten tabs, 90 seconds after they opened:

| Threads | What they wait for |
| --- | --- |
| 1 | The window: what the user does |
| 8 | A read to do (`Bus.serve`) |
| 6 | One each: a write to do, a lasting job to start, a stream to open, a request to a paired server, another launch of the application, a click on a notification |
| 1 | Nothing: it reads the desktop's look ten times a second |
| 3 | The end of a lasting job |
| 3 | The event stream: its bytes, its silence, its pings |
| 3 | The link and the preferences to change, and a request in progress |
| 2 | Nothing: kept by the pool |

Fewer would gain little: joining the four that wait for rare things into others saves about 9 MB out of 280. `BLOOD_THREADS=4` saves 1 MB: 278 MB and 39 threads at rest, against 279 and 40. The gain is in `std`.

## What is not drawn again

2 January 2027. The large project, release builds of Blood alone; the version just before the skipping is `e6e7ba3724~1`, the last `b64f68812d`. The processor of the PC was between 76 and 100 % with the work of others.

Pictures counted by a trial build, one run of 8 to 10 seconds each. The first column has the skipping already, and not what was corrected after it:

| | `b3e19d5e2f` | `b64f68812d` |
| --- | --- | --- |
| A long answer being written: pictures a second | 62 | **19** |
| of them, identical to the one before | 41 | **7** |
| Ten agents in other conversations: pictures a second | 25 | **15** |
| of them, identical to the one before | 20 | **11** |
| 60 steps of the wheel, `--dev`: pictures where the sidebar, the header and Status were drawn again | 226 of 512 (`aed95a4409`) | **5 of 434** (`da6cb33067`) |

A slow answer being written, each version started twice, by turns:

| | Before the skipping | `b64f68812d` |
| --- | --- | --- |
| Processor, % of a core | 13, 35, 40 | **5, 6, 10, 10** |
| One read of the accessible tree, s | 6.4, 2.1, 2.3 | **0.4, 0.5, 0.6, 1.1** |

The second column also has all that landed in between: one picture for each step of the words, and a tree read without waiting for the window.

`heavy.ps1` says nothing of the gain in scrolling: on that busy PC, the same old version took 47 ms of processor a frame in one run and 9.5 in another.

## Server

The two servers alone, asked over HTTP by `tools/heavy-server.ps1`: 19,197 sessions of which 18,893 subagents, 212 worktrees, ten projects, 300 Missions, a real OpenCode with an invented model. Blood is `c9e696644f`, built with `--release` by Blood 0.0.30; Rust is the pre-release above.

2 January 2027, 07:37 to 09:02, medians of five rounds in alternate order, 6 to 31 builds of others still ending when each slice began.

| | Blood | Rust | Processor, Blood | Rust |
| --- | --- | --- | --- | --- |
| Start to first answer, ms | **220** | 324 | | |
| Open ten projects, ms | 588 | 645 | 93 | 94 |
| First page of the list, ms | **23** | 39 | 15 | 47 |
| All sessions, 98 pages, s | 16.7 | **13.6** | 16.3 | **11.8** |
| Worktrees, known, ms | 7.8 | 5.8 | 0 | 0 |
| Worktrees, read afresh, ms | 1,047 | **674** | 954 | 1,328 |
| Pending requests of 212 folders, s | **2.9** | 5.0 | 2.8 | 3.1 |
| the same again, s | **3.5** | 4.4 | 3.4 | **1.9** |
| Missions: summaries, ms | 353 | 320 | 328 | 297 |
| Missions: list, ms | 536 | 578 | 469 | 532 |
| Search, common words, s | 5.0 | 4.9 | 4.2 | 5.1 |
| Search, absent word, s | 3.9 | 4.9 | 3.6 | 4.6 |
| Literal search, common words, ms | 235 | **173** | 140 | 187 |
| Literal search, absent word, 20 pages, s | 2.6 | 3.0 | 2.1 | 2.2 |
| Window on the heavy conversation, ms | 42 | **31** | 15 | 0 |
| Outline of the heavy conversation, ms | 35 | 42 | 16 | 31 |
| At rest for 30 s, ms of processor | | | 125 | **15** |
| At the end, MB private (in RAM) | 159 (37) | **19** (42) | | |
| At the end, threads and handles | 88, 345 | **28, 206** | | |

No read takes twice as long as Rust's. The private memory and the threads are those of `std` (see above).

**Two hours**, ten conversations streaming, two windows that stay and two that leave and come back some 37 times each; the processor of the PC between 42 and 100 %. On the server of `d31924e5f2`, two commits earlier. 474,550 events: none missed, none doubled, OpenCode's stream never lost.

| Sixths of the run | 1 | 2 | 3 | 4 | 5 | 6 |
| --- | --- | --- | --- | --- | --- | --- |
| Private memory, MB | 224 | 236 | 240 | 244 | 247 | 249 |
| In RAM, MB | 54 | 64 | 70 | 73 | 72 | 68 |
| Handles | 487 | 497 | 499 | 501 | 501 | 503 |
| Threads | 106 | 106 | 106 | 106 | 106 | 106 |

Everyone gone for 30 seconds: 230 MB private, 64 in RAM.

**Killed 30 times while it writes**, on an earlier build: 6,798 writes answered, none lost, no file damaged, `missions.sqlite` whole. Started again in 103 ms, 155 at worst.

**A crowd.** 250 short reads at once after the two hours, the PC at 100 %: all answered, 321 ms in the middle and 361 at worst. 250 requests of 20 seconds: all served, and a short read meanwhile takes 17 ms. On a PC of 16 processors or fewer 150 are served at once; one that finds no place for 10 seconds gets 503 with `Retry-After`, where Rust has no limit. After a crowd the server keeps 1,050 to 1,120 MB private for minutes, 96 in RAM (`gaps/server-core.md`).

**With the fork's `std`**, branch `030/thread-memory`, not pinned yet. The same server, `7a70ac4d91`, compiled twice; 2 January 2027.

| MB private (in RAM) | Official `std` | The fork's |
| --- | --- | --- |
| After the reads above, ten projects open | 154 (35) | **38** (34) |
| After 250 requests at once | 1,069 (66) | **166** (72) |
| a minute or two later | 1,008 (64) | **157** (69) |

Thirty minutes of the two hours' streaming: 50 to 60 MB private, against 211 to 226 with the official `std`, for the same 3.4 ms of processor per event; no event missed or doubled on either. Speed, the same request to both servers in turn so that both see the same PC: processor time 1.00 and 0.99 times for the two searches, 1.06 for the literal search, 0.86 for the sessions, 1.07 for the worktrees read afresh; the Missions overlap. Threads do not change: 86, of which 32 are the pool's, one per processor.

## Method

`tools/opening.ps1 -Apps EXE,EXE` times the opening: medians of nine starts of each, alternating, with a new profile and the address of a server that does not exist. `tools/heavy.ps1 -App EXE -Server EXE [-Rust] [-Large]` builds an isolated profile with `tools/try.ps1`, fills it with `tools/heavy-fill.mjs`, always the same, and drives the window, 1400 by 900. `tools/heavy-meter.cs` posts the input, reads the pixels to know when a screen stops changing, asks the window every 20 ms whether it answers, and times frames with a breakpoint on the graphics card's `Present`. Both applications talk to the same Rust server and OpenCode 2.6.7. The other starts are medians of five launches; the heavy conversation is opened cold.

## Limits

- On a hidden desktop nothing reaches a screen: a window counts as seen once Windows no longer hides it. Nobody has yet looked at the new opening on a real one.
- **Measure only when nothing builds**, which `heavy.ps1` sees to (`quiet.ps1`); it cannot hold the other programs: Rust scrolled the large list at 162 frames per second with nothing else running, at 85 above. The first figures, landed in `53b46e22ae`, shared the machine with other builds and are withdrawn: Rust scrolled at 82 frames per second there and at 239 here.
- One run of each: a difference under a fifth means nothing.
- The window is on a hidden desktop and the breakpoint slows each frame, the same for both. Compare the columns; they are not what a user feels.
- "Password to the complete screen" ends when the picture stops changing. A window that no longer answers does not change either: read it with the line under it.
- i9-14900KF, RTX 5080, a screen at 240 Hz, Windows 11. No other system.
- Rust shows more in the same place: wrapped code, an open diff, and open sections in the Status panel. Blood's password is typed, Rust's is filled in.
- An hour replayed is sixty rounds of opening, scrolling and sending at full speed, not an hour on the clock. The invented subagents hold two messages each, and the worktrees one file.
