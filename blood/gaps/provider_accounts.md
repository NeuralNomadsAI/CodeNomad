# provider_accounts

The account choice and the quota recovery are in `server/provider_usage/selection/` and `recovery/`, their wiring and routes in `accounts/`. `tools/compare-accounts.ps1` plays one scenario on both servers, with kills.

## Differences from the Rust server

- A restart owed at once is a `pending` row of `quota-waits.json`; a server killed before the account changed, and back within a minute or so, handles the refusal again. Rust only checks the accounts then.
- A choice is not cut at 15 s while a call is out: the deadline is checked after each call, and each call has its own transport timeout.
- A caller waits for the connection's turn by polling every 10 ms: `std.sync.Mutex` has no timed lock.
- The work of the event stream runs on eight workers; Rust starts a task for each.
- The `PUT` route checks the folder's ownership before the write, not again under the settings lock.
- The Rust tests that hang a provider or an activation are not ported: the fake runs on one task.
