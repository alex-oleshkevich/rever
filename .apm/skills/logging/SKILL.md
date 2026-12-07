---
name: logging
description: How rever logs with tracing. Use when adding or changing a log line, an effect, a forge call, a retry loop, an agent or MCP message, when deciding a log level or which crate logs what, or when reading or testing logs.
---

# Logging

Logs answer "what did rever just do, to what, and how did it end". Every line is an event a person
debugging a bug report would want; anything per frame, per key, per token or per retry is `debug`
or `trace`.

## Who installs, who emits

`rever-core` only emits `tracing` events and spans; it never installs a subscriber or opens a file.
Each binary installs one subscriber in `main`:

| Binary | Sink | Why |
|---|---|---|
| `rever` | `<state>/rever/rever.YYYY-MM-DD.log` | a GUI has no terminal |
| `rever-cli askpass`, `rever-cli mcp` | `<state>/rever/cli.YYYY-MM-DD.log` | stdio is the protocol |

`<state>` comes from `etcetera` (XDG state dir on Linux, the platform equivalent elsewhere). Files
rotate daily and keep 7, written by a background thread whose guard lives in `main`. Return from
`main` instead of `std::process::exit`, or the last lines are lost.

## Which part logs what

| Part | Logs |
|---|---|
| binaries | start and exit with version and platform, the `failed error=…` line, settings problems |
| effect runner | one wide line per effect with its result and duration: git batch, forge request (method, path, status, `request_id`), store write, agent spawn and exit |
| forges | rate limits and retries: the loss once at `warn`, each attempt at `debug`, recovery at `info` |
| ssh | connect, ControlMaster reuse at `debug`, disconnect and its reason |
| agents, MCP | handshake, each method with its result; message content only at `trace` |
| `update` | nothing: it is pure. Log the `Msg` that caused a surprise from the effect runner |
| GUI | `debug` for window and view changes, `trace` per key and frame |

## Writing a line

```rust
info!(review_id = %review_id, status = response.status().as_u16(), elapsed_ms, "forge request");
warn!(error = format!("{error:#}"), "submit failed");
```

- The message is a short lowercase event; the facts go in fields named like the code
  (`review_id`, never bare `id`).
- **Text from outside** (paths, forge text, agent output, remote stderr) goes in a `?` field or a
  plain string field, which `fmt` escapes. `%` and the message text are written raw.
- Errors: `error = format!("{error:#}")`, the whole chain on one escaped line.
- **Never log a secret.** Tokens, askpass answers, auth headers and agent env values get a `Debug`
  impl that prints a label or length. A redaction `Debug` has a test that formats a secret and
  checks it is absent.
