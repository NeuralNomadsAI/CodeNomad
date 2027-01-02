# Panel extensions

`cn.panels` runs a right-panel script (`init.js`, `.ts`, `.jsx` or `.tsx`) and gives it what its manifest's permissions name, nothing else. Script authors read `docs/panel-scripts/` and `dev-docs/PANEL_EXTENSIONS.md`.

```blood
let p = Panel.open(modules, permissions, context, words)?   // needs { Engine }
let wait = p.poll()                                          // timers; milliseconds until the next one
for c in p.take_calls() { ... p.settle(c.id, .Ok(answer)) }  // now or later, any order
if p.render() { ... }                                        // p.tree changed
live.show(p.tree, width)                                     // again when the tree or the width changes
painter.draw(live, mut v)                                    // in a view; what the user does comes back as a Did
for f in live.hear(did) { p.fire(f) }
let left = live.arrange(at, scene, host)                     // after each picture: fields, scrolling, rows on screen
if left.rows is .Some(r) { p.show_rows(r) }
p.close()
```

`Live` keeps what the script does not: typed text, scroll positions, a press being held.

`preview/` draws a panel folder to a picture, with the answers of its `preview.json`: `bl.ps1 build cn.panels.preview.main -o preview.exe`, then `preview.exe FOLDER OUT.png [WIDTH HEIGHT] [light]`.

- `vm.blood` is a text pipe to PsychoScript, the `ps` package of our Blood fork (`pkg/psychoscript`, same engine as the Rust application): no file, socket, process or environment on the script's side. `js/prelude.js` builds `require`, `@rune/ui`, `@rune/signal` and `@codenomad`; `js/embed.ps1` puts it and `vendor/rune.js` in `scripts.blood`, run it after changing either.
- PsychoScript strips the types, lowers JSX and turns `import` into `require` before the script starts.
- The barrier is `Panel.enter`, not the prelude: a script can tamper with what it shares a realm with. Each call is checked again there against the manifest and the input limits (depth 16, 4,096 values, 256 KiB).
- One entry runs 250 ms at most, a script holds 64 MiB at most; a script stopped by either goes on at its next entry.
- PsychoScript is narrower than a browser's JavaScript: no `eval`, `new Function`, `Proxy`, `Reflect`, `Symbol()`, `#private` members, static blocks or changed prototypes, and no object that contains itself.
- One thread at a time per panel.

| `vendor/` | From | Licence |
|---|---|---|
| `rune.js` | Rune's `rune-psychoscript` prelude: tasks, timers, signals, JSX | MIT, in the file |