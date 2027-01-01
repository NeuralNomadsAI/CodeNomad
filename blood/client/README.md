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
- `Api.send` returns any answer; `ask` requires a 2xx; `ask_json` also parses it.
- `Error` (`error.blood`) is the only error type. `e.status()`, `e.is_unauthorized()` and `e.message()` read it.

Calls block their task. Never call from the window's thread: `fork` a task and send the result back.

## JSON

- An answer with a fixed shape: a type with `@derive(std.Json)`, read by `reply.decode<T>()`.
- An open or partial one: `str_at(v, "event.data.sessionID")`, `u64_at`, `bool_at`, `len_at` (`json.blood`). A missing key and a wrong type are both `.None`.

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
