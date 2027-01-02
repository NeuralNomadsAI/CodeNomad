// Stands for `ssh -W` in the saved servers' tests: the destination says how it behaves.
//   node fake-ssh.js <ssh arguments> -- <destination>
// CN_SSH_LOG gets a line per run; every run ends while the file CN_SSH_CUT exists.
import { appendFileSync, existsSync } from "node:fs";
import net from "node:net";

const args = process.argv.slice(2);
const destination = args.at(-1);
const target = args[args.indexOf("-W") + 1];
const port = Number(target.slice(target.lastIndexOf(":") + 1));
appendFileSync(process.env.CN_SSH_LOG, `${process.pid} ${args.join(" ")}\n`);

const refuse = (said) => process.stderr.write(said + "\r\n", () => process.exit(255));
if (destination === "badkey") refuse("Host key verification failed.");
else if (destination === "locked") refuse("user@locked: Permission denied (publickey).");
else {
  setInterval(() => existsSync(process.env.CN_SSH_CUT) && process.exit(255), 20);
  // The other machine is this one, whatever it is called.
  const there = net.connect(port, "127.0.0.1", () => {
    process.stderr.write(`debug1: Server host key: ssh-ed25519 SHA256:${destination}\r\n`);
    process.stderr.write("debug2: channel 0: open confirm rwindow 1\r\n");
    process.stdin.pipe(there);
    there.pipe(process.stdout, { end: false });
  });
  there.on("error", () => refuse("channel 0: open failed: connect failed: Connection refused"));
  there.on("end", () => process.stdout.write("", () => process.exit(0)));
}
