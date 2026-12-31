// The other side of the tests: Bun as the server, Node as the client.
//   bun peer.js serve <cert.pem> <key.pem>   echoes, on a plain and a TLS port, until its input closes
//   node peer.js visit <url> <ca.pem>              talks to an echo server, and says what it got
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import tls from "node:tls";

const [, , role, ...args] = process.argv;
const hash = (data) => createHash("sha256").update(data).digest("hex").slice(0, 16);

if (role === "serve") {
  const websocket = {
    maxPayloadLength: 64 << 20,
    idleTimeout: 60,
    message(ws, data) {
      if (data === "ping me") return void ws.ping("are you there");
      if (data === "leave") return void ws.close(4001, "au revoir é");
      ws.send(data);
    },
    pong(ws, data) {
      ws.send("pong " + data);
    },
  };
  const fetch = (req, server) =>
    server.upgrade(req, { headers: req.headers.get("sec-websocket-protocol") ? { "sec-websocket-protocol": "two" } : {}, data: {} })
      ? undefined
      : new Response("no", { status: 403 });
  const tls = { cert: Bun.file(args[0]), key: Bun.file(args[1]) };
  const deny = Bun.serve({ hostname: "127.0.0.1", port: 0, fetch: () => new Response("no", { status: 403 }) });
  const plain = Bun.serve({ hostname: "127.0.0.1", port: 0, fetch, websocket });
  const secure = Bun.serve({ hostname: "127.0.0.1", port: 0, fetch, websocket, tls });
  console.log(`${plain.port} ${secure.port} ${deny.port}.`);
  for await (const _ of process.stdin);
  process.exit(0);
}

if (role === "visit") {
  tls.setDefaultCACertificates([readFileSync(args[1], "utf8")]);
  const ws = new WebSocket(args[0], ["one", "two"]);
  ws.binaryType = "arraybuffer";
  const next = () => new Promise((resolve) => (ws.onmessage = (e) => resolve(e.data)));
  ws.onerror = (e) => console.log("error " + (e.error?.cause ?? e.error ?? e.message));
  ws.onclose = (e) => {
    console.log(`closed ${e.code} ${e.reason} ${e.wasClean}`);
    process.exit(0);
  };
  ws.onopen = async () => {
    console.log("open " + ws.protocol);
    for (const size of [0, 5, 125, 126, 65535, 65536, 3_000_000]) {
      const sent = new Uint8Array(size).map((_, i) => i * 7);
      const got = next();
      ws.send(sent);
      console.log(`${size} ${hash(new Uint8Array(await got)) === hash(sent)}`);
    }
    const got = next();
    ws.send("héllo 😀");
    console.log(await got);
    ws.close(4000, "bye");
  };
}