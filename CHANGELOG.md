# Changelog

All notable changes are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org).

## [Unreleased]

### Changed

- The project is now called **Wisp** instead of Wispcord. The binaries are `wisp` and `wisp-cli`, the crates are `wisp-core`, `wisp-app` and `wisp-cli` (not published to crates.io), the log variable is `WISP_LOG`, and the repository moved to `arctos-afk/wisp` (the old URL redirects)
- A login saved by Wispcord is moved to the new keyring entry the first time it's loaded, and the old config folder (with `theme.toml`) is moved to the new location on startup, so nothing has to be set up again
- `wisp-app`: the gear button opens Settings instead of a small menu; Log out is in Settings now, like Discord
- `wisp-core`, `wisp-app`: faster in big servers. The channel list reads a per-server index instead of scanning every channel of every server, mouse hovers and the typing timer no longer make the chat screen walk all shown messages for images, the emoji picker's ~1,900-emoji list and the `:`/`@`/`#` suggestions are built once and reused instead of on every update, the image queue checks for duplicates in constant time, and `@` suggestions look at the 2,000 most recent messages instead of every cached one

### Added

- `wisp-core`, `wisp-app`: file uploads. The attach button opens the system's file dialog (on Linux through the desktop portal, so it works on X11 and Wayland), and files dropped on the window are attached too (not on Wayland yet, see docs/platforms.md). Picked files show as cards above the message box with an image preview, name, size and a remove button, and a message can be only files. Up to 10 files per message, within your Nitro tier's size limit (10 MB, 50 MB or 500 MB); files are streamed from disk, not loaded into memory. A failed upload puts the files back
- `wisp-app`: a Settings page covering the window, like Discord's, with an Appearance page to switch between a Discord-style and the Material interface. The Discord style uses Discord's colours, sizes and layout: the white pill next to the open server, 34 px channel rows with small corners, small-caps category headings, a 48 px header with the topic inline, a rounded box for the message box, Discord's reactions and tooltips. The choice is saved in `settings.toml` and applies straight away; a custom `theme.toml` still wins
- Theme token `layout.variant` (optional, `"material"` or `"discord"`)

- `wisp-core`: `markdown` module that parses Discord's markdown: bold, italic, underline, strikethrough, spoilers, inline code and code blocks, quotes, headings, subtext, lists, links, mentions, custom emoji and timestamps
- `wisp-app`: messages are rendered as markdown. Mentions show names, `#channel` mentions open the channel, spoilers reveal on click, and timestamps show in local time
- `wisp-app`: clicking a masked link shows where it really goes before opening it; only `http` and `https` links open
- `wisp-core`, `wisp-app`, `wisp-cli`: captchas during QR login. When Discord asks for one, it's served on a one-off local page that opens in your browser (the CLI prints the link), and the login continues once you solve it. Verified against a real captcha
- `wisp-core`: `cdn` module with avatar, server icon, emoji and attachment preview URLs, and a downloader that only talks to Discord's media hosts, never sends the token and caps each image at 8 MB
- `wisp-app`: avatars next to messages, server icons in the server list, image attachments as previews (click to open the full file), other attachments as buttons with their size, and custom emoji images in reactions and emoji-only messages. Messages that are only emoji (custom or normal, up to 27) show them big, like Discord
- `wisp-core`, `wisp-app`, `wisp-cli`: `:shortcodes:` like `:sob:` turn into emoji when sending, and `:name:` turns into a server's custom emoji when Discord would let you use it (current server only without Nitro, no animated ones; any server with Nitro). Code, links and `\:escaped:` text are left alone
- `wisp-app`: an emoji picker next to the message box, with search, Unicode's categories and a tab for the server emoji you can use. Typing `:` and two letters shows up to eight suggestions above the message box (server emoji first); server emoji show which server they are from, ↑ and ↓ move through them, and Tab or Enter picks the highlighted one. In the picker the arrow keys move around the grid, Enter picks and Escape closes it
- `wisp-app`: looks much closer to Discord. The server list has the white pill for the selected and hovered server and a home button; the channel list has 48 px headers, hash and speaker icons, collapsible categories, avatars for DMs and people in voice, and a user panel with your avatar, status dot and a gear menu for logging out; the chat header shows the channel topic; messages highlight on hover and grouped ones show their time in the gutter; the message box has the attach and emoji buttons inside it; and the emoji picker is a popup with every category in one list (the side column jumps to a category and highlights the one in view) and a preview of the hovered emoji. Interface icons are Material Symbols (Rounded, Apache 2.0)
- `wisp-app`: Material Design look. The built-in theme is now Material Dark (Material 3's baseline dark colours), with a navigation rail and tonal indicator for servers, a navigation drawer for channels, a top app bar with the topic under the channel name, reactions as filter chips, files as tonal buttons, a pill-shaped message box and search fields, and Material tooltips. The old colours are still there as `themes/discord-dark.toml`
- `wisp-app`: the interface font is Roboto (SIL Open Font License 1.1), bundled as one variable font file (about 490 KB), so text looks the same on Windows and Linux
- `wisp-core`: messages carry their embeds, including the ones Discord adds later through `MESSAGE_UPDATE` once a link preview is ready. A malformed embed is skipped instead of failing the whole message
- `wisp-core`: the image downloader also accepts Discord's proxy for images from other sites (`images-ext-N.discordapp.net`), and `cdn::embed_media_url` sizes embed images through it. The original image on the linked site is never fetched
- `wisp-app`: embeds show as cards with the provider, author, title, description and fields (with markdown), thumbnail, image and footer, and a strip in the embed's colour. Links straight to a picture or GIF show just the image. Links that only come from an embed ask before opening
- `wisp-app`: like Discord, the message box is focused whenever a channel is open: when you open it, after picking an emoji, and when you start typing anywhere else in the window. The emoji picker focuses its search box while open
- `wisp-core`, `wisp-app`: typing `@` suggests people and roles and `#` suggests channels, in the same list as `:` emoji (arrow keys, Tab and Enter work the same). A picked mention shows as `@username` or `#channel` in the message box and is sent as a real mention. People are the ones Wisp has seen (recent message authors, DM recipients, people in voice) until the member list arrives; roles follow Discord's rules (mentionable ones, or all of them with Mention Everyone, which also offers `@everyone` and `@here`)
- `wisp-app`: message text can be selected with the mouse and copied with Ctrl+C. Double-click selects a word and triple-click the whole paragraph; links still open with a plain click. Selection stays within one paragraph for now
- `wisp-app`: interface polish. Channel, DM and category rows have their labels centred vertically, long names end in "..." instead of running into the scrollbar, group DM initials are at most two letters, your own avatar shows in the user panel (the status dot's ring used to cover it), the server list no longer shows a scrollbar, and all interface icons are the outlined Material Symbols instead of a mix of filled and outlined
- Theme tokens `colors.divider`, `colors.outline` and `colors.message_hover` (optional)
- Theme tokens `colors.link`, `colors.mention` and `colors.mention_background` (optional, so existing theme files still work)

### Security

- `wisp-app`: an embed's link opened without the "leaving" confirmation whenever its URL appeared anywhere in the message's raw text, including as the hidden target of a masked link like `[docs.rs](https://evil.example)`. Only links the message shows as plain URLs open without asking now (#6)
- `wisp-core`, `wisp-app`: the local captcha page handles each connection on its own, so an idle connection (a browser's spare one, or another program's) can't stall it, and it sets `frame-ancestors 'none'`. The GUI checks that the page URL really is `http://127.0.0.1:<port>/` instead of only checking its start (#10)

### Fixed

- `wisp-app`: on Windows the app could crash right at startup inside AMD's OpenGL driver (seen on a laptop with AMD and NVIDIA GPUs), because the renderer set up OpenGL on the window next to Vulkan or DX12. Wisp now uses only Vulkan and DX12 on Windows unless `WGPU_BACKEND` says otherwise (#11)
- `wisp-app`: typing a `:` after a multi-byte space (no-break or full-width) crashed the app (#5)
- `wisp-app`: a failed send put the text back into whatever channel was open, even if it was meant for another one, and with two quick sends it could restore the wrong message. Typing while a voice channel was open filled a hidden draft and sent typing indicators. A late reply for older messages grew the list of the channel open at the time. Failed image downloads were never retried; they're retried after a minute now (#7)
- `wisp-core`: mentions, custom emoji and timestamps stayed raw markup when followed by more than about 512 bytes of non-ASCII text, and `:shortcodes:` inside existing `<:name:id>` markup could get expanded before long non-ASCII text (#8)
- `wisp-core`: logging out could leave the old Wispcord login in the keyring when removing the new one failed, so the next start was logged in again (#9)
- `wisp-app`: the message list could panic with "Downcast widget state" after loading older messages or switching channels, because iced's keyed column reuses widget state without checking its type and the list mixed messages with the header line (#3)
- `wisp-app`: scrolling to the bottom of a channel jumped back to the top, because setting the thin scrollbar dropped the list's bottom anchor (#4). Opening the emoji picker also no longer resets the scroll position

## [0.3.1] - 2026-11-29

### Fixed

- `wispcord-core`: accounts with a lot of servers couldn't connect, because READY (about 20 MB) was bigger than one WebSocket frame may be. The gateway now uses `zlib-stream` compression like the official client, which also cuts the data sent on every login and reconnect (#1)
- `wispcord-core`: the new gateway decompression could try to allocate about 1 GB up front on a broken stream; the first allocation is now capped at 16 MB (#2)

### Changed

- `wispcord-app`: message times use `jiff` instead of `chrono`, which is no longer maintained
- CI runs `cargo audit` directly instead of through `rustsec/audit-check`, which needed permission to create checks and still ran on Node 20

## [0.3.0] - 2026-11-28

### Security

- `wispcord-app`: text from Discord shown in the GUI goes through the same cleaning, including the close reason in the connection status
- `wispcord-app`: the token typed into the login screen is redacted in debug output
- `wispcord-cli`: strip control characters and bidi overrides from everything it prints, so messages and names can't inject terminal escape sequences
- `wispcord-core`: only resume the gateway over `wss://` URLs, since the token is sent right after connecting

### Fixed

- `wispcord-core`: rate limits longer than 60 seconds return an error instead of silently blocking
- `wispcord-core`: API error messages are capped at 300 characters
- `wispcord-app`: theme sizes that are `nan`, `inf` or out of range are rejected instead of breaking the layout

### Added

- `wispcord-app`: the first GUI (binary `wispcord`), built with iced
  - QR code login with a "confirm on your phone" step, pasting a token as a fallback, and reusing the saved login
  - Server list, channel list in sidebar order with categories and voice members, DMs, and your name and connection status with a logout button
  - Message list grouped by author, with edits, attachments and reactions, that loads older messages as you scroll up
  - Message box with typing indicators both ways, and a read-only notice where you can't send
  - All colours and sizes come from a theme file; a `theme.toml` in the config folder replaces the built-in "Discord Dark" theme
- `wispcord-core`: `TYPING_START` events and `Http::trigger_typing`
- `wispcord-core`: `text::clean` for making text from Discord safe to display, shared by both clients
- `cargo audit` in CI

### Changed

- Minimum Rust version is now 1.88 (iced 0.14 needs it)

## [0.2.0] - 2026-11-28

### Added

- `wispcord-core`: the gateway reconnects by itself with backoff and resumes the session, so missed events are replayed
- `wispcord-core`: `GatewayHandle` for sending commands (voice state updates, forced reconnect)
- `wispcord-core`: per-route REST rate limits from Discord's headers, plus the global limit
- `wispcord-core`: message history paging (`before`, `after`, `around`)
- `wispcord-core`: `Store` with guilds, channels, roles, DMs, users, messages (edits, deletes, reactions) and voice states
- `wispcord-core`: permission calculation for channels, including overwrites and threads
- `wispcord-cli`: `/more` to load older messages, `/reconnect` to test resuming, voice channels with who's in them, hidden channels left out and read-only ones marked

### Changed

- `wispcord-core`: `gateway::spawn` now returns a handle and the event receiver
- `wispcord-core`: `Http::messages` takes a `MessagesAnchor`
- Minimum Rust version is now 1.82

## [0.1.0] - 2026-11-28

### Added

- `wispcord-core`: QR code login via Discord's remote auth gateway
- `wispcord-core`: token type with redacted `Debug` output
- `wispcord-core`: gateway connection (identify, heartbeat, READY and MESSAGE_CREATE)
- `wispcord-core`: REST client for current user, message history and sending, with 429 retries
- `wispcord-cli`: terminal client for logging in, browsing servers, channels and DMs, reading and sending messages
- `wispcord-core`, `wispcord-cli`: save the login in the OS credential store and reuse it; `--logout` removes it
- `wispcord-core`: send the full set of client properties on identify
- CI on Windows and Linux

[Unreleased]: https://github.com/arctos-afk/wisp/compare/v0.3.1...HEAD
[0.3.1]: https://github.com/arctos-afk/wisp/compare/v0.3.0...v0.3.1
[0.3.0]: https://github.com/arctos-afk/wisp/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/arctos-afk/wisp/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/arctos-afk/wisp/releases/tag/v0.1.0
