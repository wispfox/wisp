# Architecture

## Crates

| Crate | Path | Purpose |
|---|---|---|
| `wispcord-core` | `crates/core` | Discord protocol and state. No UI code. |
| `wispcord-cli` | `crates/cli` | Terminal frontend used to test `core` |

Planned: `wispcord-voice`, `wispcord-media`, `wispcord-plugin` and the iced
GUI `wispcord-app` (see [PLAN.md](../PLAN.md)).

## `wispcord-core`

- `auth`: the `Token` type, QR login (`auth::remote`) and saving the token in
  the OS credential store (`auth::storage`). `Token`'s `Debug` output is
  redacted, so it can be passed around and logged safely. Call `expose()` only
  where the token is sent to Discord.
- `http`: `Http`, a REST client. Clones share one rate limiter. A 401 becomes
  `Error::InvalidToken`. `messages()` pages through history with
  `MessagesAnchor::{Latest, Before, After, Around}`.
- `ratelimit` (private): per-route buckets learned from Discord's
  `X-RateLimit-*` headers, plus the global limit. Requests wait when their
  bucket is empty instead of hitting a 429. On a 429 we record the limit and
  retry, up to 3 times.
- `gateway`: `gateway::spawn(token)` starts a background task and returns a
  `GatewayHandle` (for sending commands like voice state updates) and an
  `mpsc::Receiver<Event>`. It reconnects by itself, see below. Dropping the
  receiver closes the connection.
- `store`: `Store`, the in-memory state. Feed it every `Event` with
  `apply()`. It tracks guilds, channels, roles, the current user's roles, DMs,
  users, cached messages (with edits, deletes and reactions) and voice states,
  and answers permission questions (`permissions()`, `can_view()`,
  `can_send()`).
- `permissions`: the `Permissions` bitfield and Discord's permission
  calculation (owner, roles, administrator, then channel overwrites).
- `model`: hand-written serde types. Fields are lenient (`#[serde(default)]`)
  because user-account payloads change shape depending on client capabilities.

## Data flow

```
login (QR, saved, or pasted token) -> Token
Token -> Http          (REST: current user, history, send)
Token -> gateway task  -> Event channel -> frontend -> Store::apply
frontend reads Store   (channels, messages, permissions, voice)
```

The frontend owns the `Store` and applies each event before reacting to it.
History loaded over REST goes in through `Store::insert_history`.

## Reconnecting

The gateway task keeps the session id, resume URL and last sequence number
from READY. When the connection drops it waits (exponential backoff with
jitter, 1s up to 60s) and connects to the resume URL with a RESUME, so Discord
replays the events we missed. If Discord says the session can't be resumed,
it identifies again and the frontend gets a fresh `Event::Ready`.

Frontends see `Event::Reconnecting`, then `Event::Resumed` or `Event::Ready`.
`Event::Closed` only comes for errors retrying can't fix, like an invalid
token. To resume later, our own closes use code 4000, because Discord drops
the session on 1000 and 1001.

## Messages in the store

Live messages are capped at 500 per channel (oldest dropped first). History
loaded by scrolling back can grow a channel up to 5000. Messages are sorted by
id, which is also creation order, and duplicates from replayed events are
ignored.

## TLS

Everything uses rustls with the `ring` provider, so there's no OpenSSL
dependency on Linux. Binaries must install the provider at startup:

```rust
let _ = rustls::crypto::ring::default_provider().install_default();
```
