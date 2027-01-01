# cn.client

What the application knows about a server: requests, live events, and one file per feature on top.

## Calling the server

```blood
fn rename(b: Backend, title: str) needs { Api } fails { Error } {
    let _ = ask(b, patch(b.api("sessions/${seg(b.session)}")).json(body))?
}
```

- `Backend` (`backend.blood`) says where: connection, base address, workspace, session. It is plain data: clone it, hand it to a task. `b.api(rest)` builds CodeNomad's routes, `b.instance(rest)` OpenCode's.
- `get`, `post`, `put`, `patch`, `delete` (`request.blood`) build a `Request`; `.query(k, v)`, `.header(k, v)`, `.json(text)`, `.timeout(ms)` and `.max(bytes)` refine it. Defaults: 30 s, 2 MiB. Use `seg(text)` for any path segment that isn't a constant. A full address under the backend's base, as `cn.client.apis.url` builds, is accepted too.
- OpenCode's catalogues (models, providers, agents, skills...) are kept with their `ETag`, and read once for all who ask at the same time. `.header("Cache-Control", "no-store")` avoids it.
- `Api.send` returns any answer; `ask` requires a 2xx; `ask_json` also parses it.
- `Error` (`error.blood`) is the only error type. `e.status()`, `e.is_unauthorized()` and `e.message()` read it.

Calls block their task. Never call from the window's thread: `fork` a task and send the result back.

## JSON

- An answer with a fixed shape: a type with `@derive(std.Json)`, read by `reply.decode<T>()`.
- An open or partial one: `str_at(v, "event.data.sessionID")`, `u64_at`, `bool_at`, `len_at` (`json.blood`). A missing key and a wrong type are both `.None`.

## Live events

One `stream.Live` serves the application: `fork { live.serve() }`. Its streams are shared by connection.

- Something which refreshes when told: `live.listen(scope, .None)`, `live.connect(id, b)`, then `live.wait(id, ms)` and `live.with { mut h => h.next(id) }`. `.Skipped` and `.Closed` mean that events were missed: read again.
- After a sleep or a network change: `live.probe()`.

An open conversation does more: it reads the rows, adds live events to them without a gap or a repeat, reads again after a loss, and sends prompts once. `recovery/desk.blood` runs it:

```blood
let desk = cn.client.recovery.Desk.open(live, b)
fork { desk.run(live) }                                                          // needs recovery.Window
desk.post(live, .Show { generation, target: .Some(.Latest), older_page: false }) // never waits
for e in desk.take() { ... }                                                     // when Window.wake was called
```

- `Event` (`recovery/reader.blood`) is what the window applies, in order. Ignore events of rows until the `Reading` of the last generation shown.
- `Event.Preview` shows the last messages while the first `Rows` is read. Only draw them: the next `Rows` replaces them.
- A `Send` is answered by exactly one `Sent`. `Unconfirmed` is never sent again: the rows tell.
- `Event.Ended` is followed only by the `Sent` still awaited. Keep `run` going until it returns.
- The steps of a subagent, live: `subagent(b, child, parent)` checks that the session belongs to this conversation and returns its backend, for another `Desk`.
- `reader.blood` and `events.blood` decide, `talk.blood` adds the stream and the commands: none has a clock, a task or a request. Test them with `recovery/bench_tests.blood`.

## Which server answers

Call `attest(b)` once signed in: it returns the server's identity and all of `api/meta`. From then on, event streams of that address check again before they open, and stay closed if another server answers.

- `Known.identity(b)` tells what is known without a request: `id`, `mismatch`, `supports(capability)`, `platform()`, `same_server(next)`.
- Before a write, `is_revoked()` or `is_unchecked()` ask for a new `attest(b)`. Key what is kept between runs on `id`, not on the address.

## HTTPS and paired servers

`main` provides, once for the application:

```blood
provide { cn.tls.Native, cn.tls.Mozilla, cn.tls.Live(.None), http.DnsLookup, http.Client.Reactor(cn.client.REACH), cn.client.Api.Live } {
    fork { cn.client.serve_pins() }
```

- Without `serve_pins()`, requests to a server known by its certificate fail with `NotSent`. It runs each of these connections in its own `cn.tls.Live(.Some(pin))`, so that a pin never applies to another server.
- `pairing.read_input(text)` sorts what was typed or scanned; `pairing.pair(link, name)` trades a link for a `Paired`. Store its origin, credential and pin, and come back with `pairing.return_to`. Read `Pins.pin_of(b.conn)` again after the first answer: it then also holds the server's key, which survives a certificate renewal.
- `device_approval.ask(...)` gives the code to show, then `wait` blocks until someone answers, 5 minutes at most. `snapshot` and `decide` are the server's side.
- `PinMismatch` means the server showed another certificate: never retry without the pin.

## Against a real server

`pwsh -NoProfile -File blood\client\live\run.ps1 -Build` starts an isolated OpenCode, repository and server, runs every
call of these modules and prints one line per call. `live/` itself only reads `CN_LIVE_URL`, `CN_LIVE_PASSWORD` and
`CN_LIVE_REPOSITORY`, so `-Server` points it at any server with the same command line. Add new calls there.

`pwsh -NoProfile -File blood\tools\try.ps1 -App blood\tools\try-desk.cmd -Keep` opens a real conversation with `recovery.Desk`, sends,
loses the stream in the middle of an answer and opens it again. The result is `desk.log` in the profile it prints.
`blood\tools\try-server.ps1` tries sign-in, events and pings alone.

## Tests

For many calls on one route, `provide { cn.client.Api.Script([(status, body)]) }` answers in order and `ScriptLog.sent()` lists the requests (`api_script_tests.blood`).

Otherwise provide the `http` package's stub under the real `Api`, then read what was sent; see `api_tests.blood`:

```blood
let fake = http.ClientStubConfig.empty().with_route(http.StubRoute.text(.Get, .Exact("/api/meta"), 200, "{}"))
provide { http.Client.Stub(move fake), std.sys.Clock.Fixed, std.sys.Random.Live, Api.Live } {
    let b = Api.open("http://127.0.0.1:4000")?
    let _ = ask(b, get("api/meta"))?
    assert http.ClientStubCtrl.requests()[0].url == "http://127.0.0.1:4000/api/meta"
}
```
