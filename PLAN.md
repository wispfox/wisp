# Wisp: a native Rust Discord client

A lightweight, non-Electron desktop client that talks to Discord's real API.

> **Risk note:** Third-party clients break Discord's ToS. Do development on an alt
> account. Keep request rates reasonable, never automate actions, and act like a
> normal client.

---

## Where things stand (2026-12-03)

**Released:** 0.3.1 (on `main`, tagged). **In progress:** 0.4.0, all of it
on the branch `feat/rich-content`, pushed and not merged into `main` yet.
Issues #3 to #11 are fixed there and close when it merges.

On the branch so far: markdown, images, embeds, emoji (shortcodes, picker,
`:` autocomplete), `@`/`#` mention autocomplete, file uploads, selectable
text, keyboard navigation, a Settings page with the Discord or Material
style, a performance pass, the captcha page (verified), and a fix for a
Windows startup crash in AMD's OpenGL driver (#11).

**Next steps, in order:**

1. Custom emoji drawn as images inside message text. Message text is drawn
   by our own widget (`crates/app/src/selectable.rs`): put an invisible
   placeholder span where the emoji goes and draw the image over its bounds.
   Copying gives `:name:`. Animated ones stay still for now.
2. "Frequently used" emoji at the top of the picker and first in `:`
   suggestions: count uses when sending, save them in `emoji_usage.toml`
   next to `settings.toml` (capped, written at most every few seconds),
   rank by count and recency like Discord, skip custom emoji that can't be
   used in the current channel.
3. Twemoji, if it's in 0.4.0 (see the open questions): ask before
   downloading, 72 px PNGs from jdecked/twemoji, an emoji style setting
   ("Discord (Twemoji)" or "System"), credit in the README and an About
   section in Settings.
4. A review of everything since the last one (uploads, settings and the
   Discord layout, the store index, caches, and 1 to 3), fixing what it
   finds through issues.
5. When it's been used for a while: a PR from `feat/rich-content` into
   `main`, then the 0.4.0 release steps from AGENTS.md.

**Still to check by hand in the app** (things tests can't cover): the
Discord style in Settings, attaching files (including one over the size
limit) and dropping files on the window, Ctrl+C on selected text, typing
with nothing focused, and the arrow keys in the `:`/`@`/`#` suggestions.

**Setting up another machine:** clone, `git switch feat/rich-content`, then
see the README for building. The login is in the OS keyring, so log in
again with the QR code on each machine; settings and themes live in the
config folder (see docs/themes.md) and aren't synced.

---

## Goals

- A native desktop app with low memory use and fast startup
- Text chat good enough to use every day: servers, channels, DMs, reading, sending
- A clean split between protocol code and UI, so the UI can be swapped later
- **Runs on Windows and Linux (X11 + Wayland)** as equals, not a port
- Looks and feels close to the official Discord client by default
- **Themes and plugins** are core features, not afterthoughts
- **Eventually: voice, video and screen share.** These come later, but early
  design choices must not block them (see "Designing for voice/video now").

## Non-goals (for now)

- Mobile
- Compatibility with existing BetterDiscord/Vencord CSS themes or JS plugins
  (they target Discord's web DOM, which we won't have)
- Account creation, server management, settings editing

---

## Architecture

```
wisp/                 (cargo workspace)
├── crates/
│   ├── core/       # Discord protocol: no UI code
│   │   ├── gateway   # WebSocket: connect, heartbeat, identify, resume, dispatch events
│   │   ├── http      # REST client (reqwest): messages, channels, guilds, rate limits
│   │   ├── model     # hand-written serde types
│   │   └── store     # in-memory state cache: guilds, channels, members, messages
│   ├── voice/      # (later) voice WS, UDP/RTP, encryption, DAVE E2EE, Opus
│   ├── media/      # (later) audio I/O, video capture/encode/decode, screen capture
│   ├── plugin/     # plugin host: sandboxed runtime + stable plugin API
│   ├── cli/        # throwaway terminal frontend for testing core
│   └── app/        # the real GUI
└── PLAN.md
```

**Data flow:** the gateway task receives events and updates the `store`, then
notifies the UI over a channel. The UI reads from the store. User actions go
through `http`, and the gateway confirms them when the matching event comes
back.

**Async:** `tokio` throughout. The UI framework runs its own loop and talks to
core over `tokio::sync` channels.

### Designing for voice/video now

These cost little up front and avoid a rewrite later:

- **Gateway is extensible.** Handle `VOICE_STATE_UPDATE` / `VOICE_SERVER_UPDATE`
  and be able to send op 4 (voice state update) from the start, even if
  unused. Track who's in which voice channel in the `store` from 0.2.0.
- **Real-time work stays off the UI thread.** Audio capture/playback and
  encoding run on dedicated threads, with lock-free ring buffers between them.
  Never route audio through the UI event loop.
- **The GUI framework must be able to draw video.** That means streaming
  textures or a custom GPU widget at 30-60 fps. iced (wgpu shader widget) and
  Slint can both do this. Check this in a small prototype before committing to a
  framework.
- **Media is its own crate.** Protocol code doesn't touch devices, and UI code
  doesn't touch codecs.

### Cross-platform (Windows + Linux)

Rule: platform-specific code lives behind a small trait in `media`/`app`
(e.g. `ScreenCapturer`, `Notifier`, `GlobalHotkeys`), with one implementation
per OS selected via `#[cfg(target_os = ...)]`. Everything else is shared.

| Area | Windows | Linux | Notes |
|---|---|---|---|
| GUI | iced (winit) | iced (winit), X11 + Wayland | Same code |
| Token storage | Credential Manager | Secret Service (GNOME Keyring / KWallet) | `keyring` crate covers both; fall back to an encrypted file if no secret service is running |
| Config/cache paths | `%APPDATA%` | XDG dirs (`~/.config`, `~/.cache`) | `directories` crate |
| Notifications | Toast | freedesktop notifications | `notify-rust` covers both |
| Mic/speaker | WASAPI | PipeWire/PulseAudio (via ALSA) | `cpal` covers both |
| App/system audio for streams | WASAPI (process) loopback | PipeWire | Separate impls |
| Screen capture | Windows Graphics Capture | xdg-desktop-portal ScreenCast + PipeWire (Wayland), X11 capture fallback | Separate impls; Wayland forces the system picker dialog |
| Hardware video encode | Media Foundation / NVENC / AMF | VA-API / NVENC | Likely via ffmpeg bindings for both |
| Global push-to-talk hotkey | Win32 hotkeys / raw input | X11 grabs; Wayland only via the GlobalShortcuts portal (support varies by desktop) | Hardest cross-platform piece |
| Packaging | MSI/installer (`cargo-wix`) or portable .exe | AppImage, Flatpak, AUR | Flatpak needs portal-based capture anyway |

- **CI:** build + test on both Windows and Linux from 0.1.0, so nothing
  OS-specific slips in unnoticed.
- **Testing:** develop on both regularly. Wayland and X11 should each get a
  manual check before a release.

### Look and feel

- **Discord-like layout:** server rail (round icons, pill indicator) | channel
  sidebar with categories + user panel at the bottom | message pane with
  grouped messages (avatar + name on first message of a group) | member list.
- **Two styles, picked in Settings, Appearance:** "Material" (Material Design
  3, the default) and "Discord" (as close to Discord's client as we get).
  Each is a built-in theme whose `layout.variant` also switches sizes and
  shapes (see docs/themes.md). A user `theme.toml` overrides both.
- **Colors:** defined as theme tokens, never hard-coded.
- **Font:** Discord's own font (gg sans) is proprietary, so it isn't
  bundled. Roboto (OFL) is bundled and used everywhere. Themes may point to
  a locally installed font later.
- **Icons:** Material Symbols (Rounded, outlined, Apache 2.0), bundled.
- **No Discord logos/branding assets** bundled; user avatars, server icons and
  emoji come from Discord's CDN at runtime like any client.

### Themes

- **Token-based themes:** a theme is a file (TOML) of named tokens: colors,
  font family/sizes, radii, spacing, avatar shape, message density, and
  optional background image. The whole UI reads from these tokens.
- Hot-reload theme files from a `themes/` folder so editing is instant.
- Ship "Material Dark" (the default), "Discord Dark", a light theme and a compact theme as examples.
- **Limit (accepted):** with iced, themes restyle the UI but can't freely
  rearrange layout like CSS can. Layout options (e.g. hide member list,
  compact mode, server rail position) are exposed as theme settings instead.
- **Implementation:** a `Theme` struct loaded from TOML, passed to every
  widget's style function (iced's per-widget `style` closures), so no widget
  has its own hard-coded colours.
- **Early check:** in 0.3.0, confirm iced handles a long, virtualized,
  variable-height message list and inline images smoothly. That's the
  riskiest UI piece in iced.

### Plugins

- **Runtime:** sandboxed, so a plugin can't steal your token or read files.
  Options: WASM via `wasmtime`/`extism` (any language, strong sandbox) or Lua
  via `mlua` (easy to write, quick to load).
- **Plugin API (versioned):**
  - Events: message received/edited/deleted, channel switched, voice joined, ...
  - Hooks: modify outgoing messages, transform incoming messages before render
    (e.g. translations, hide blocked users), add slash-style local commands
  - UI extension points: message context-menu items, toolbar buttons, settings
    page, badges/decorations on messages and users. No arbitrary UI injection
    into a native app, so we offer fixed slots instead.
  - Storage: per-plugin key/value settings
  - Permissions declared in a manifest (e.g. "send messages", "network access")
    and approved by the user on install
- Plugins can never read the token; API calls go through the host.
- Built-in features can be written as plugins too, which keeps the API
  honest (message logger, show hidden channels, etc. are classic examples;
  note some of these increase ban risk).

### Login

Two methods, both in `core/auth`:

1. **QR code (primary).** You scan a code with the Discord mobile app, the same
   way the official desktop client's login screen works. Discord issues a
   fresh token for this client, rather than reusing one copied from somewhere
   else. That should avoid the forced logout seen with pasted tokens (needs
   testing).
   Flow (Discord's "remote auth" gateway):
   - Generate an RSA-2048 key pair and connect to the remote-auth WebSocket
   - Send the public key, then decrypt the server's nonce to prove you hold
     the private key
   - Server returns a fingerprint. Render the URL `https://discord.com/ra/<fingerprint>` as a QR code
   - Phone scans it and the server sends the encrypted user preview (avatar and
     name, for "confirm on your phone")
   - User approves on the phone, which yields a ticket. Exchange it over REST
     for an encrypted token, then decrypt it
   - Handle timeout/cancel, and regenerate the QR when it expires
   - Crates: `rsa` (OAEP/SHA-256), `sha2`, `base64`, `qrcode`
2. **Paste token (fallback/dev).** A simple text field. Known issue: for you
   this logs you out everywhere, so treat it as a dev/debug path.

Both paths end the same way: validate the token (`GET /users/@me`), store it
in the OS keyring, connect to the gateway. On a 401, wipe the stored token and
return to the login screen.

---

## Key decisions (to settle early)

| Decision | Options | Leaning |
|---|---|---|
| GUI framework | iced, Slint, egui, Tauri (system webview) | **Decided: iced.** Native, lightest, renders video via wgpu. Trade-off accepted: token themes + layout toggles, and plugins use fixed UI slots |
| Plugin runtime | WASM (`wasmtime`/`extism`), Lua (`mlua`), Rhai | WASM for safety + any language; Lua if quick scripting matters more |
| Theme format | TOML tokens | **Decided: TOML**, mapped onto iced styles |
| Models | hand-rolled serde vs `twilight-model` | **Decided: hand-rolled**, lenient (`#[serde(default)]`). User payloads differ too much from bot ones; use twilight as a reference |
| Login | paste token, QR code (remote auth), embedded webview | **QR code + paste token** (see "Login") |
| Token storage | plaintext file vs OS keyring | `keyring` crate (Credential Manager / Secret Service) |
| Message cache | memory only vs SQLite | Memory first, SQLite later for offline/fast start |
| Audio stack (later) | `cpal` + `audiopus`, AEC via `webrtc-audio-processing`, noise suppression via `nnnoiseless` | As listed |
| DAVE E2EE (later) | Rust implementation (look for one, e.g. `davey`) vs FFI to Discord's `libdave` (C++) | Use a Rust crate if one is mature, else FFI |
| Video codec (later) | `openh264`, hardware encode via Media Foundation / ffmpeg | `openh264` first, hardware encode for screen share |
| Screen capture (later) | Windows Graphics Capture (`windows-capture`); Linux: xdg-desktop-portal + PipeWire (`ashpd` + `pipewire` crates) | As listed |
| File dialogs | `rfd`, native dialogs vs GTK | **Decided: `rfd` 0.15** through the XDG portal on Linux (no GTK). 0.15 because later versions need Rust 1.92 |
| Settings storage | TOML next to `theme.toml` | **Decided:** `settings.toml` in the config folder |
| Graphics backends | wgpu: all backends vs a subset | **Decided:** Vulkan + DX12 on Windows (OpenGL crashed in AMD's driver on a hybrid laptop, #11); iced's default on Linux |

---

## Milestones

### 0.1.0: Spike (proves the protocol works)
- [x] Workspace + `core` + `cli` crates
- [x] CI building on Windows + Linux
- [x] QR login in the terminal (draw the QR with Unicode blocks) + paste-token flag
- [x] Connect to the gateway with a token, heartbeat, identify
- [x] Parse `READY`: print guilds and channels
- [x] Stream `MESSAGE_CREATE` to the terminal
- [x] Send a message via REST

**Done when:** you can chat in a channel from the terminal.

### 0.2.0: Solid core
- [x] Reconnect + resume (sessions, sequence numbers, backoff)
- [x] REST rate-limit handling (buckets, 429 retry-after)
- [x] State store: guilds, channels, roles, members, DMs
- [x] Permission calculation (which channels can I see or send in?)
- [x] Fetch message history (pagination)
- [x] Edits, deletes, reactions events
- [x] Voice states in store (who's in which voice channel), shown read-only

### 0.3.0: Basic GUI
- [x] Discord-like layout: server rail | channel sidebar + user panel | messages | (member list later)
- [x] All styling from theme tokens (default "Discord Dark" theme)
- [x] Login screen: QR code (with phone-confirm preview) + "use token instead" option
- [x] Keyring storage, auto-login, log out, handling for expired/revoked tokens (the CLI already does this)
- [x] Message list with scroll-back (virtualized)
- [x] Message input, send, typing indicator
- [x] DMs view

**Done when:** you can use it instead of the official client for basic text chat.

### 0.4.0: Rich content
- [x] Discord markdown (bold, code blocks, spoilers, quotes)
- [x] Mentions (users, roles, channels), rendered and autocompleted. People are limited to those seen so far until the member list lands in 0.5.0
- [ ] Custom + unicode emoji. Done: shortcodes, server emoji with Discord's usage rules, big emoji-only messages, emoji images in reactions. Left: custom emoji drawn as images inside message text (they still show as `:name:`)
- [ ] Emoji picker (search, recent, server emoji), and `:` autocomplete in the message box. Done: the picker (all categories in one list, search, server emoji, arrow keys) and `:` autocomplete with Tab. Left: "Frequently used" emoji
- [ ] Twemoji (Discord's emoji look, CC-BY 4.0, from jdecked/twemoji) bundled for big emoji, reactions and the picker; credit it in the README and an About screen. Inside text needs a colour font (Mozilla's Twemoji COLR), only if iced's text engine picks it up reliably
- [x] Selectable message text (drag, double/triple click, Ctrl+C) with our own text widget
- [x] Keyboard: the message box stays focused in channels, Tab/arrows in suggestions, arrows in the picker
- [x] Code review of everything since 0.3.1 (issues #5 to #10, fixed)
- [x] Image attachments + async image loading/cache
- [x] Embeds (link previews and bot embeds)
- [x] Upload files: the attach button, drag and drop, previews, Nitro size limits

### 0.5.0: Polish
- [x] Show Discord's captcha when login asks for one, for the user to solve. Decided: a one-off local page opened in the user's browser instead of an embedded web view (no WebKitGTK dependency on Linux). Confirmed against a real captcha on 2026-12-03.
- [ ] Unread indicators + mentions badge (read states)
- [ ] Notifications (Windows toast + freedesktop on Linux)
- [ ] Packaging: Windows installer/portable exe, Linux AppImage (+ Flatpak/AUR later)
- [ ] Member list (lazy guild subscriptions, undocumented)
- [ ] Replies, threads
- [ ] Settings, keyboard navigation
  - Setting: emoji style, "Discord-style (Twemoji)" or "System"
  - Done early (0.4.0): the settings page itself, and the interface style, "Discord" or "Material"

### 0.6.0: Themes + plugins
- [ ] Theme loader with hot reload, theme picker in settings
- [ ] Plugin host: runtime, manifest, permissions prompt
- [ ] Plugin API v1: events, message hooks, context-menu/toolbar/settings slots, storage
- [ ] Two or three example plugins
- [ ] Plugin/theme folder + docs for writing them

### 0.7.0: Voice
- [ ] Join/leave via gateway op 4, receive voice server + session info
- [ ] Voice WebSocket: identify, heartbeat, select protocol, speaking events
- [ ] UDP: IP discovery, RTP packets, transport encryption (AEAD modes)
- [ ] DAVE end-to-end encryption (MLS-based, required on Discord)
- [ ] Opus encode/decode, jitter buffer, per-user mixing
- [ ] Mic capture + speaker playback (`cpal`), device selection
- [ ] Echo cancellation, noise suppression, voice activity detection / push-to-talk
- [ ] UI: voice channel members, speaking indicators, mute/deafen, per-user volume

**Done when:** you can sit in a voice call with friends using the official client
and they can't tell the difference.

### 0.8.0: Video + screen share
- [ ] Receive and decode camera video (codec negotiation, RTP depacketization)
- [ ] Render video tiles in the GUI
- [ ] Send camera video (capture, encode, packetize, bitrate adaptation)
- [ ] Watch screen shares ("Go Live" streams use a separate stream connection)
- [ ] Share screen/window (Windows Graphics Capture; Linux portal + PipeWire; hardware encode)
- [ ] Stream audio (application/system audio capture)

This is mostly undocumented. Expect to reverse-engineer it from the official
client's traffic and existing projects.

### Later
- [ ] SQLite message cache, search

---

## References

- Discord developer docs (gateway, REST, permissions): bot-focused but mostly applicable
- `twilight` (Rust): models, gateway reference implementation
- **Dissent** (Go/GTK4), **Abaddon** (C++/GTK): how user-client quirks are handled
- `discord-userdoccers` (community docs for user-account API behaviour)

## Open questions

- What is "yapfast"? (couldn't find it; get a link/screenshot to use as a style reference)
- How closely to mimic the official client's identify properties and headers
- Why does pasting a token force a global logout? Does a QR-issued token avoid it?
- Answered: the remote-auth ticket exchange does ask for a captcha after several logins in a row, and our local captcha page works with it (verified 2026-12-03, see docs/protocol-notes.md).
- Twemoji: in 0.4.0 or later? Compiled into the binary (simplest, several MB bigger) or shipped next to it (smaller exe, better for packaging)?
- Does the official client expand `:shortcodes:` in the middle of a word (`x:x:y`)? We do; see docs/protocol-notes.md
- Should images be refused above a pixel limit before decoding? Only matters if Discord's proxy ever returns an unresized huge image
- How much of the undocumented user-only API we actually need for MVP
- Push-to-talk on Wayland: is the GlobalShortcuts portal good enough on your desktop, or is voice activity the default there?
- Is there a Rust DAVE implementation mature enough to use, or do we bind libdave?
- Which video codecs Discord requires vs merely offers (H.264 / VP8 / VP9 / AV1)
