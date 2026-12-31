# Hidden page reads

`cn.lightweb` reads a page for an agent without showing it: Markdown, HTML, text, a script's answer, a PNG, after clicks, typing and scrolling if asked.

```blood
let page = read(exe, Ask { url: "http://127.0.0.1:5173/", wants: [.Markdown, .Screenshot], steps: [.Click { target: "#save" }] })?
```

It runs the released [blood-browser](https://github.com/context-dot-dev/blood-browser) executable once per read (`VERSION`, with the SHA-256 of each file in `FILES`) and is called from a worker. The visible preview stays on the system web view, `cn.webview`.

Why a process and not a library:

- its packages do not resolve as `.Git` dependencies of Blood 0.0.28, and pin 0.0.21;
- checking its whole workspace took 16 GB;
- its authors ask to open trusted pages only on Windows, where a crash ends the process: here that costs one read.

The process has the user's rights and no sandbox. The engine follows the web's origin rules, except that a `file:` page can read any local file: only `http:` and `https:` are accepted. `Ask.origins` limits what a page contacts.

The test on a real page needs `CN_LIGHTWEB_EXE` and `CN_LIGHTWEB_URL` (a page with an `h1`) and passes without doing anything when they are missing.