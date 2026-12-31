# Gaps: lightweb

- Nothing downloads the engine yet: `read` takes the path of an executable. An installer would fetch `RELEASE` + the file of `FILES`, check its SHA-256 and unpack the `.gz` ones. There is no macOS Intel or Windows ARM release.
- No agent tool calls it yet.
- Steps and script travel on the command line: about 32,000 characters on Windows.
- Each read starts from an empty session: no cookies kept, no page left open between two reads.