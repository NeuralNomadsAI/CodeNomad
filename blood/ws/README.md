# cn.ws

WebSockets for both sides, and the byte stream under them, over a plain socket or `cn.tls`.

```blood
Dep { name: "cn.ws", source: .Path { path: "../ws" }, caps: [.Clock, .Fs, .Net, .Process, .Random, .Scheduler], allow_ffi: true }
```

Functions say `needs { cn.ws.Io }`: the network, clock, poll and random services, and a `tls.Tls` such as `cn.tls.Live`. Connecting also needs `cn.ws.Native`.

## `Socket`: messages

```blood
// Client. The roots of `std.sys.TlsRoots`, or the pin of `cn.tls.Live`, judge a `wss:` server.
let s = cn.ws.Socket.connect(cn.ws.Wire.new()?, "wss://host/path", [("authorization", key)], .None, MAX, 10 * SECOND)?
// Server, once the request's head is read. `key_of` is none when the request does not ask properly.
let s = cn.ws.Socket.accept(move wire, cn.ws.key_of(headers) ?? return, .None, MAX)?

let sent = s.say(text)                               // `say_bytes`, `ping`; false once the connection is over
match s.recv(.Some(5 * SECOND)) {                    // `.None` waits without limit
    .Text { text } => ..., .Binary { bytes } => ...
    .Ping | .Pong => ()                              // a ping was already answered
    .Bell => ...                                     // another task called `Handle.wake`
    .Timeout => ..., .Closed { code, reason } => ... // 1005: no code given; 1006: no goodbye
}
s.close(1000, "")                                    // or `drop`, at once
```

- `connect` fails with `Refused { status, .. }` when the server answers something else than a WebSocket; the other failures say it was not reached.
- A message over `MAX` bytes ends the connection with 1009, bad UTF-8 with 1007, anything else forbidden with 1002.
- `queue` and `ping` never wait: what the peer does not take yet, `queued()` bytes, leaves during `recv`. `bye` says goodbye without closing.
- A send waits while the peer takes no more, up to 30 seconds without progress. Meanwhile up to 1 MiB of what the peer sends is kept, so two sides that both write do not hold each other.

## `Handle`: from another task

`wire.handle()` or `s.handle()`, before the wait it must reach; `release` it at the end. `wake` rings the bell: to send from another task, put the message in a channel, `wake`, and let the socket's task send it. `cut` ends everything at once, a connection attempt and its name's resolution included; `mend` lets a last word out after it.

## `Wire`: bytes

`dial`, `accept` (TLS) or `adopt` (an open plain socket, with what was already read of it), then `wait`, `unread`, `take`, `push`, and `finish` or `close`. An HTTP client or an HTTPS listener can be written over it.

`relay(move a, move b)` carries an upgraded connection both ways, as previews and SideCars need, until one side ends or a handle of `a` cuts it.

Tasks cannot share a `tls.Server`: the one that accepts calls `cn.ws.session(server)` and sends the session with the socket to the one that will call `Wire.accept`.

## Names and addresses

`cn.ws.Dns` is a `std.sys.Dns` that gives up after 10 seconds, for a program's root. `peer(fd)` says where a socket's visitor calls from, and `interfaces()` lists this computer's addresses.

The tests need `bun` and `node`.