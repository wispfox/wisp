# Architecture

## Crates

| Crate | Path | Purpose |
|---|---|---|
| `wisp-core` | `crates/core` | Discord protocol and state. No UI code. |
| `wisp-cli` | `crates/cli` | Terminal frontend used to test `core` |
| `wisp-app` | `crates/app` | The iced GUI, binary `wisp` |

Planned: `wisp-voice`, `wisp-media` and `wisp-plugin` (see
[PLAN.md](../PLAN.md)).

## `wisp-core`

- `auth`: the `Token` type, QR login (`auth::remote`) and saving the token in
  the OS credential store (`auth::storage`). `auth::captcha` serves Discord's
  captcha on a local page for the user to solve in their browser. `Token`'s `Debug` output is
  redacted, so it can be passed around and logged safely. Call `expose()` only
  where the token is sent to Discord.
- `http`: `Http`, a REST client. Clones share one rate limiter. A 401 becomes
  `Error::InvalidToken`. `messages()` pages through history with
  `MessagesAnchor::{Latest, Before, After, Around}`. `send_message_with_files`
  sends attachments as multipart form data, streamed from disk; the request
  is rebuilt (files reopened) for each attempt, since a streamed body can't
  be retried.
- `upload`: `Upload` (a file on disk to attach) and Discord's limits: 10
  files per message, and the per-file size for the user's Nitro tier.
- `ratelimit` (private): per-route buckets learned from Discord's
  `X-RateLimit-*` headers, plus the global limit. Requests wait when their
  bucket is empty instead of hitting a 429. On a 429 we record the limit and
  retry, up to 3 times.
- `emoji`: telling Unicode emoji apart from text (for emoji-only messages)
  and turning `:shortcodes:` into emoji before sending.
- `cdn`: URLs for avatars, server icons, custom emoji and attachment previews,
  and `Cdn`, which downloads them. It only fetches `https` URLs on
  `cdn.discordapp.com`, `media.discordapp.net` and `images-ext-N.discordapp.net`,
  doesn't follow redirects, never sends the token, and stops at 8 MB.
- `inflate` (private): decompresses the gateway's `zlib-stream` transport
  compression, with a 256 MB limit per payload.
- `gateway`: `gateway::spawn(token)` starts a background task and returns a
  `GatewayHandle` (for sending commands like voice state updates) and an
  `mpsc::Receiver<Event>`. It reconnects by itself, see below. Dropping the
  receiver closes the connection.
- `store`: `Store`, the in-memory state. Feed it every `Event` with
  `apply()`. It tracks guilds, channels, roles, the current user's roles, DMs,
  users, cached messages (with edits, deletes and reactions) and voice states,
  and answers permission questions (`permissions()`, `can_view()`,
  `can_send()`).
- `markdown`: Discord's markdown flavour, parsed into blocks of styled spans.
  Never panics and limits nesting depth, since the input is from other users.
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

## `wisp-app`

An iced application with three screens: starting (checking the saved login),
login and chat.

- `app.rs`: top-level state and message routing between screens.
- `login.rs`: QR login (the default) and pasting a token.
- `chat.rs`: the main screen. Owns the `Store`, the `Http` client and the
  gateway connection.
- `tasks.rs`: everything async. Core's errors aren't `Clone`, so results are
  turned into strings before they become UI messages.
- `images.rs`: the image cache (64 MB, oldest dropped first) and a download
  queue with at most 6 requests at a time. After each update (except mouse
  hovers, the typing timer and finished downloads, which can't change what's
  shown) the chat screen queues the images it shows, newest messages first. Attachment
  previews reserve their size before loading, so the list doesn't jump.
  Custom emoji inside text stay `:name:` because iced's rich text can't hold
  images; emoji-only messages and reactions show the images.
- `selectable.rs`: the widget message text is drawn with, since iced 0.14
  can only select text inside inputs. It keeps one paragraph per
  `\n`-separated line and stacks them itself, because iced's `hit_test` only
  reports a byte offset within a line. The selection is drawn by splitting
  spans at its edges and filling the selected pieces' bounds. Drag selects,
  double-click selects a word, triple-click the whole paragraph, Ctrl+C
  copies, and a click elsewhere clears it, so only one piece of text is
  selected at a time. Selection doesn't cross from one paragraph or message
  into the next yet.
- `embed.rs`: link previews and bot embeds as cards. `embed::media` decides
  which proxied images an embed shows and at what size; the image loader and
  the view both use it, so they always agree on the URLs. Embed text is
  capped at Discord's own limits and its markdown is cached under the
  message id plus a suffix, which also keeps its spoilers apart from the
  message's.
- `suggest.rs`: the suggestions above the message box: `:emoji`, `@people`
  and roles, and `#channels`. The message box is plain text, so a picked
  mention goes in as `@username` or `#channel` and the chat screen keeps a
  map from that label to its markup (`<@id>`, `<#id>`, `<@&id>`), applied
  outside code when sending. Only picked labels are replaced, so typing
  `@someone` by hand stays text.
- `picker.rs`: the emoji picker and `:` suggestions. All categories form one
  list, like Discord's; since every line has a fixed height, jumping to a
  category and finding the one in view are simple sums, and only the rows
  near the visible area are built. Custom emoji go into the
  draft as `:name:` and only become `<:name:id>` when sending, so the usage
  rules are checked again at that point.
- `icons.rs`: interface icons from Google's Material Symbols (Rounded, Apache
  2.0), bundled from `crates/app/icons` with their license. They're
  single-colour SVGs tinted with a theme colour when shown. The interface
  font is Roboto, bundled from `crates/app/fonts` and set as the default
  font in `main.rs`; widgets use `theme::FONT` and `theme::BOLD`, never
  `Font::DEFAULT` (the system font).
- `rich.rs`: renders `wisp_core::markdown` blocks as iced rich text,
  resolving mentions through the store. Clicking a masked link shows its real
  target before opening it, and only `http`/`https` URLs are handed to the OS.
  Parsed markdown is cached per message id (and content) so typing doesn't
  reparse every visible message.
- `theme.rs`: theme tokens (see [themes.md](themes.md)) and the widget styles
  built from them. Widgets never use colours directly. A theme's
  `layout.variant` (Material or Discord) picks the layout: `Tokens::metrics`
  gives the sizes that differ, the views branch on the variant where the
  structure differs (server indicator, category headings, header), and
  `Colors` carries the variant so style functions can follow it too.
- `platform.rs`: setup that differs per OS, one function per OS. So far the
  graphics backends: Vulkan and DX12 on Windows (#11), iced's default
  elsewhere.
- `settings.rs`: what Settings saves, in `settings.toml` next to
  `theme.toml`. So far the interface style, which picks the built-in theme;
  the app reloads the theme when it changes, no restart needed.

The gateway runs inside an iced task as a stream of messages. Its abort
handle lives in the chat screen, so leaving the screen (logging out) closes
the connection. The QR login works the same way.

The message list renders at most the newest 50 messages of a channel, plus
50 more each time you scroll to the top, and only fetches older history
from Discord once everything cached is shown. It is anchored to the bottom,
so loading older messages doesn't move what you're looking at. Note that
iced then reports the scroll offset from the bottom.

All text from Discord goes through `wisp_core::text::clean` before it is
shown, which removes control characters and bidi overrides.

## TLS

Everything uses rustls with the `ring` provider, so there's no OpenSSL
dependency on Linux. Binaries must install the provider at startup:

```rust
let _ = rustls::crypto::ring::default_provider().install_default();
```
