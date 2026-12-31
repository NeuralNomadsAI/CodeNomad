# host

- Owned families: `std` keeps the Job Object handle private, so there is no "family is empty" query. `stop` ends members left once the leader exits instead of leaving them the rest of the grace. Unblocked by `std.sys.IoChild` exposing its group.
- Owned families on POSIX: a descendant that leaves the process group (`setsid`) is not followed, unlike the Rust `/proc` walk and macOS environment marker.
