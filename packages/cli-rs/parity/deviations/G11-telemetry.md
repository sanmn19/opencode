# G11: Log files

Both clients write logs only to the shared file in `<data>/log`.

Rust:

- Each record is appended to the log file at once, one write per line, instead of in batches.
- Debug and trace records of third-party crates (HTTP, TLS) are left out at every level; the client's own crates
  follow `--log-level`.
- The "cli starting" record also has `client=<OPENCODE_CLIENT or opencode-native>`, because TS and Rust records share
  one file.
- Panics are logged to the same file (`message="panic …" thread=… backtrace=…`), not to a separate file.

Reason: the Rust client produces no spans, and the remaining differences are not visible to users. The extra
field tells the two clients' records apart in the shared file.
