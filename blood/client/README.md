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
