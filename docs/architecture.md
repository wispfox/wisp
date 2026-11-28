# Architecture

## Crates

| Crate | Path | Purpose |
|---|---|---|
| `wispcord-core` | `crates/core` | Discord protocol. No UI code. |
| `wispcord-cli` | `crates/cli` | Terminal frontend used to test `core` |

Planned: `wispcord-voice`, `wispcord-media`, `wispcord-plugin` and the iced
GUI `wispcord-app` (see [PLAN.md](../PLAN.md)).

## `wispcord-core`

- `auth`: the `Token` type and QR login (`auth::remote`). `Token`'s `Debug`
  output is redacted, so it can be passed around and logged safely. Call
  `expose()` only where the token is sent to Discord.
- `http`: `Http`, a REST client. Retries on 429 using `retry_after` (up to 3
  times). A 401 becomes `Error::InvalidToken`.
- `gateway`: `gateway::spawn(token)` starts a background task and returns an
  `mpsc::Receiver<Event>`. Dropping the receiver closes the connection. The
  last event is always `Event::Closed(reason)`.
- `model`: hand-written serde types. Fields are lenient (`#[serde(default)]`)
  because user-account payloads change shape depending on client capabilities.

## Data flow (0.1.0)

```
login (QR or token) -> Token
Token -> Http          (REST: current user, history, send)
Token -> gateway task  -> Event channel -> frontend
```

The frontend owns all state for now. A shared state store in `core` comes in
0.2.0.

## TLS

Everything uses rustls with the `ring` provider, so there's no OpenSSL
dependency on Linux. Binaries must install the provider at startup:

```rust
let _ = rustls::crypto::ring::default_provider().install_default();
```
