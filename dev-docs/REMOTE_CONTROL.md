# Remote Control

Remote Control reaches CodeNomad without an inbound port. The OpenTunnel relay forwards encrypted traffic to the backend's OpenTunnel client, which terminates TLS and passes HTTP to a dedicated loopback ingress. TLS protects the application contents; hostnames, connection timing and traffic sizes remain visible to the relay. Direct HTTPS uses the backend's own TLS listener and its own paired devices.

## Detailed guides

| Topic | Guide |
| --- | --- |
| Standalone CLI, admission, direct HTTPS devices and local HTTP checks | [REMOTE_ACCESS_ADMISSION.md](REMOTE_ACCESS_ADMISSION.md) |
| Saved-profile relay and remote backend proofs | [REMOTE_RELAY.md](REMOTE_RELAY.md) |

## Transport

`packages/server-rs/src/remote_control/tunnel.rs` uses the Rust OpenTunnel client and the device's shared `default` identity. CodeNomad persists its own random `codenomad-<hex>` route. Keep per-route PROXY protocol off. Start allows five minutes for identity, certificate and attachment; Stop closes the bridge and preserves the shared identity.

`packages/server-rs/src/remote_control/mod.rs` persists launch resume in the device registry. Automatic resume requires the private data directory's live-PID `remote-control.owner` lease (`lease.rs`) and exits if another backend holds it. An explicit Start request from the UI can proceed while another backend holds the lease. A background resume from the saved choice issues no pairing code. Explicit Stop clears the launch choice; tunnel failure or backend shutdown leaves it available for a later launch. Rune Settings → Remote Access (`packages/rune-app/src/settings/remote.rs`) polls while connecting, shows devices even when the tunnel is off and offers Stop after a failed resume with launch still enabled. Start and its cancellation carry the same `X-CodeNomad-Remote-Start` UUID; a late receipt is reconciled by `tunnelPairingId`. Whole-tunnel Stop uses DELETE or a POST Stop without a Start UUID.

Targeted Stop waits for the matching Start to roll back the saved launch choice, including during lease acquisition. If that write fails, Stop returns HTTP 503 and status reports `state: "error"` with `startsOnLaunch: true`. Retry with the same UUID or whole-tunnel Stop. A different UUID leaves that choice intact.

Backend shutdown waits up to 15 seconds for Remote Control teardown. A timeout, lost completion signal or failed shutdown task makes the global shutdown result `incomplete`. Teardown continues after a timeout and retains the lease until the tunnel and ingress close.

## Administrator policy

`packages/server-rs/src/host/cli.rs` validates the inherited policy. An unrecognized nonempty `CODENOMAD_REMOTE_CONTROL` value or an invalid `CODENOMAD_LOCKED_HOST` stops startup.

- `CODENOMAD_REMOTE_CONTROL=disabled` disables tunnel start/resume, pairing and device authorization. The host can still list and revoke devices. Settings follows `disabledByAdministrator`.
- `CODENOMAD_LOCKED_HOST=<address>` overrides the launch address, `--host` and saved listening mode. `/api/meta` reports `listeningLocked`; Rune disables the listening switch.

## Device approval

- Production `serve` allows an unpaired client to request access on a tunnel or advertised direct HTTPS origin with an existing paired device on that channel. Unauthenticated `/api/auth/status` can advertise `deviceApprovalAvailable`. `POST /api/remote-control/device-requests` and its `/claim` and `/cancel` endpoints require the exact channel Host and Origin. The requester gets a six-character code and a claim proof; `/cancel` requires the requester's proof to match a live pending request or approval receipt on that channel. One request can be pending at a time; it lasts three minutes, and new requests are admitted at most once per minute. Tunnel Stop and failure clear tunnel requests and approvals; direct HTTPS requests keep their own lifetime (`packages/server-rs/src/auth/remote.rs`, `packages/server-rs/src/auth/devices/approval.rs`).
- Paired clients on the same channel and authenticated local-host clients read `GET /api/remote-control/device-requests` and approve or refuse through `POST /api/remote-control/device-requests/decision`. Remote paired reads and decisions check the live principal against the locked, persisted registry; local-host reads and decisions verify that the pending request's tunnel or advertised direct HTTPS origin is still active and record no `approvedBy` device name. Approval requires the typed code; wrong codes count toward the shared pairing failure limit and the five-attempt ceiling per request. `remoteControl.deviceRequestsChanged` invalidates the authorized read; Rune shows pending requests in **Settings → Remote Access → Paired devices** (`packages/server-rs/src/auth/devices/approval/decision.rs`, `packages/rune-app/src/settings/remote/approval.rs`).
- An approved browser or native direct connection claims its device cookie using the proof. A saved-server requester polls for approval, then its home backend redeems the grant through `server-pair` on the same channel. The approver's logout invalidates an outstanding grant. Approval and redemption check the 32-device limit; if redemption hits that limit or persistence fails, it releases the claim reservation for retry within the grant's lifetime. Redemption rechecks the channel and approver authority through atomic publication, consumes the proof on success and stores the approver's name (`packages/server-rs/src/auth/devices/approval.rs`, `packages/server-rs/src/auth/devices/approval/redemption.rs`).

## Validation

- `packages/server-rs/src/remote_control/tests.rs` covers launch resume, cancellation, ownership and tunnel lifecycle with simulated transport.
- `packages/server-rs/src/auth/remote_tests.rs`, `packages/server-rs/src/auth/devices/tests/` and `packages/server-rs/src/auth/logout_tests.rs` cover pairing, channel admission and revocation.
- `packages/server-rs/src/auth/remote_tests/memory_gate.rs` covers memory admission for paired devices. `packages/server-rs/src/previews/backend/tests.rs` covers config and instruction writes through SSH.
- `packages/server-rs/src/remote_control/cli_pair/tests.rs` and `packages/server-rs/tests/serve/remote_control_cli.rs` cover direct HTTPS and tunnel CLI pairing, `--address` selection, administrator policy refusal, shared-directory registration ownership, configured HTTPS aliases, exact-origin pairing, SideCar opt-in and device revocation across pooled requests.
- Relay, preview and SSH coverage lives in `packages/server-rs/src/previews/backend/tests.rs`, `packages/server-rs/src/previews/direct_tests.rs` and `packages/server-rs/src/previews/ssh/tests.rs`. Voice coverage lives in `packages/server-rs/src/speech/live_tests.rs`.

## Agent conventions

- Keep Remote Control first in Remote Access. The direct HTTPS picker lists the recommended reachable address first when available and shares the pairing link and QR card with the tunnel. Listening mode, the loopback password and reachable addresses with expandable QR codes live in **Direct access**. The disclosure defaults to open in listening mode All and collapsed in Local; a manual toggle overrides that default (`packages/rune-app/src/settings/remote.rs`, `packages/rune-app/src/settings/remote/direct.rs`).
- Keep ingress membership authoritative. Never grant local authority from a forwarding header or substitute direct access for a stopped tunnel.
