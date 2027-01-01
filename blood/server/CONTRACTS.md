# How a server area plugs in

An area is a folder and a namespace (`server/git/`, `cn.server.git`). It joins the server through one file, `server/areas.blood`: one line per area in each list there. Git keeps both sides of a conflict in that file. `server/service/service.blood` is the smallest real area, `server/meta/meta.blood` a read, `server/server_tests.blood` shows a stream, a WebSocket and bodies.

## Routes

```blood
pub fn route(app: cn.server.App, mut ex: cn.server.Ex) -> bool needs { cn.server.Machine } fails { cn.server.fs_util.Refusal } {
    if ex.on(.Get, "/api/things/:id") { ex.json(200, read(app, ex.params[0])?); return true }
    if ex.on(.Delete, "/api/things/:id") { remove(app, ex.params[0])?; ex.send(204, "", ""); return true }
    false
}
```

- Add `if things.route(app, mut ex)? { return true }` to `dispatch`. Put literal paths before `:name` ones. `*` takes the rest of the path. HEAD follows GET; 404 and 405 are automatic.
- A handler is plain blocking code on its own task. It may wait; it holds only its connection.
- **Request:** `ex.method`, `ex.path`, `ex.params`, `ex.field("q")` (query), `ex.header("lower-case")`.
- **Body:** nothing is read before you ask. `ex.body(max)`, `ex.json_body(max)` (413, 415, 400 included; `cn.server.BODY` is axum's 2 MiB default), or `ex.read(mut into)` piece by piece.
- **Caller:** the gate runs before `dispatch` and fills `ex.caller` (`Local`, `Device`) and `ex.channel` (HTTPS and the tunnel only). `ex.browser` tells a paired browser or phone from a paired server relaying its own window. Never read a cookie or token. What carries its own capability, such as a preview's content, goes in `open` instead, before the gate. Rust's `principal.live()` is `ex.live()`: check it after a long wait, before publishing.
- `ex.all(name)` lists a repeated header; `ex.last()` closes the connection after the answer.
- **Answer:** `ex.set` and `ex.add` (repeating) for headers first, then once `ex.json`, `ex.send` or `ex.stream`.
- **Errors:** `fail fs_util.refusal(404, "Workspace not found")` goes out as `{"error": …}`, plus `code` when set. For another shape, `ex.json(status, …)`.
- A trap (index, overflow, `requires`) ends the whole server. On request data use `get_view`, `checked_add`, `??`.

## Streams and WebSockets

- `ex.events()` then `ex.event(name, data)`; `ex.stream(status, type)` then `ex.write(bytes)`; `ex.upgrade()?` then `ex.recv(max, ns)`, `ex.say(text)`, `ex.say_bytes`.
- `ex.queue(text)` and `ex.ping()` never wait: what the peer does not take yet, `ex.queued()` bytes, leaves during `recv`. `ex.hang(code, reason)` says why a WebSocket ends, a revoked session included; `ex.abort()` cuts an answer so that it cannot pass for a whole one.
- Every write answers false once nobody listens: return. `ex.wait(ns)` and `recv` answer `Closed` when the client left, its session ended or the server stops.
- To push from another task: keep a `Channel` in the area's state and a handle from `ex.handle()`. Publish, then `handle.wake()`; the stream wakes with `Bell` and drains the channel. Release the handle when the stream ends.

### Relaying a WebSocket to another server

`cn.ws` (`blood/ws`) holds the other end: a `Wire` carries bytes, a `Socket` messages, over a plain socket or TLS, and `Handle.cut` ends either from any task.

```blood
let cut = ex.handle()                 // a cn.ws.Handle: leave a share where a revocation finds it, release both
let up = cn.ws.Wire.new()?
up.dial(host, port, roots, until)?    // a last argument pins the address `host` was checked as; then push the request's head and read the answer's
ex.set("sec-websocket-accept", accept)
ex.relay(move up)                     // answers 101 with the headers set, then carries bytes both ways, those already read included
```

`relay` returns when a side ends, `cut` is called, the caller's session ends or the server stops. Neither side is read faster than the other takes. An area that reads the messages itself (live voice, the tunnel) keeps `upgrade`, `recv` and `say` towards the caller and a `cn.ws.Socket` towards the other server, one task each, woken through `ex.handle()` and `Socket.handle`.

## Paired devices

- `ex.caller` is `.Device { id, epoch }`. What outlives the request keeps both, and checks `devices.current(app, id, epoch)` before it publishes: a revocation, or a device that signs out, moves the epoch.
- The device's own requests and streams are cut by the core. What an area holds for it ends in `areas.blood`: `revoked(app, id)` (all devices when `id` is empty), `device_removed`, `device_renamed`. One line per area in each; they run outside every lock of the registry.
- The tunnel: `devices.set_tunnel(app, url, connected)` opens and closes it to devices; its requests carry `Channel { ingress: true, .. }`. `pair.open_tunnel` and `pair.close_tunnel`, once it is connected and before it closes, let `codenomad pair` reach it.
- `/previews/` over HTTPS goes to `remote_preview` in `auth/remote.blood`, before the devices are read; the previews area replaces its 404.

## OpenCode and its events

- `app.opencode.acquire(until)` waits for the connection and gives a `Link`: `link.e.fetch(cn.server.opencode_wire.call(path).within(ms), max)`, `json_call` for a body. `link.id` names this attachment; `app.opencode.is_current(id)` says whether it still is the one in use. Call `app.opencode.failed(link, why)` when it does not answer. `std.http.Client.Live` refuses OpenCode's address.
- To follow OpenCode: one line in `heard(app, endpoint, kind, event)` of `areas.blood`, called in order, outside every lock, on the task that reads the stream. Return at once: put what takes time in the area's `Channel`, for its background task. `lost(app)` is called when the stream breaks.
- `publish(app, event)` sends a JSON event to every open interface.
- Folders: `cn.server.worktrees.workspace_folder(app, id)` for an open project, `resolve` for a folder of it, `cn.server.direct.target_of(app, directory)` for the folder of a conversation. Confine a path with `launch.scope()`, empty when every folder is allowed, never with `launch.root`.
- A layer may take the server: `pub layer Live(app: cn.server.App): Host needs { . }`, then `provide { Live(app) } { . }`.

## Shared state

- One field in `App`, one line in `App.new`, one in `App.close`. The field is the area's own type, made of `Mutex`, `Atomic`, `Semaphore` and `Channel` fields. Do not declare that type `linear`: it could not be shared.
- `app.things.with({ mut t => … })` copies out what it needs. No I/O, no wait and no other area's lock inside.

## Background work and shutdown

- `tasks.push_linear(("things.sweep", fork { things.sweep(app) }))` in `run_with`. Loop on `while app.pause(ns) { … }` and return when it is false. A task still running 10 s after the server stops is named in the log and on stderr.
- Work a request starts but does not wait for goes into the area's channel, for its background task. A task cannot outlive its scope.
- `app.stop()` ends pauses, streams and the listener; requests under way get 5 seconds, then `ex.live()` is false. `app.dismiss(who)` does the same to one session.

- `app.restart()` stops, then starts the server again; a stop wins.

## Files, processes, environment

- `app.wake` keeps the computer awake: the reader of OpenCode's stream calls `observe(kind, session)` for each event and `forget()` when the stream is lost.
- `app.log.write(.Warn, "area", text)` writes `logs/server.log`. Never a secret, a link or a message.
- `app.launch.data` is the folder of `config.yaml`, `state.yaml` and the rest. Both servers must read the same files: same names, same shapes, unknown keys kept. YAML goes through `cn.server.settings`. Replace a file with `std.sys.Fs.write_atomic`; hold the area's mutex over read, change and write.
- Short commands: `std.sys.Process.run_status` with a timeout. A process that lives on, or has children: `cn.host`, never a kill by parent ID.
- `std.sys.Env` cannot be used from a task: `app.launch.env` is the one the server started with.

## Tests

```blood
provide { cn.server.Machine } {
    let app = cn.server.App.new(.{ data: dir })
    defer app.close()
    let got = cn.server.call(app, "GET", "/api/things/1", [("x-a", "b")], "")
    assert got.status == 200
}
```

`call` runs the whole path (parser, gate, dispatch, answer) without a network, signed in; `ask` sends only the headers you give it; `reach` takes the `Channel` too, for a request over HTTPS. Use `std.test.TempDir` for `data`.

## Limits

At most `places()` requests, streams and WebSockets under way at once, on both listeners together: each holds a task. That is 150 on a computer of 16 processors or fewer, and more above. More of them wait, 10 seconds at most, then are answered 503 with `Retry-After: 1`. Event streams leave 50 places to the rest. A silent connection holds none. Over HTTPS, 128 connections may belong to nobody yet, 64 per address; past that the oldest is cut.
