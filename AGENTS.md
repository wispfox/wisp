# AGENTS.md

Instructions for AI coding agents working in this repository.

## Project

**Wisp** is a native Rust desktop client for Discord that uses Discord's
real API. It is not Electron and it is not a Discord clone backend. Target
platforms are **Windows and Linux (X11 + Wayland)**, treated equally.

The full roadmap, architecture and decisions are in [PLAN.md](PLAN.md). Read
it before starting larger work, and keep it in sync when a decision changes.

## Roadmap

Each milestone in [PLAN.md](PLAN.md) is a release:

| Version | Name | Goal |
|---|---|---|
| `0.1.0` | Spike | QR/token login, chat in a channel from the terminal |
| `0.2.0` | Solid core | Reconnect/resume, rate limits, state store, permissions, history |
| `0.3.0` | Basic GUI | Discord-like iced client, usable for basic text chat |
| `0.4.0` | Rich content | Markdown, mentions, emoji, images, embeds, uploads |
| `0.5.0` | Polish | Unreads, notifications, member list, replies/threads, packaging |
| `0.6.0` | Themes + plugins | Theme loader, plugin host, plugin API v1 |
| `0.7.0` | Voice | Voice calls incl. DAVE, noise suppression, push-to-talk |
| `0.8.0` | Video + screen share | Camera, watching and sharing streams |
| `1.0.0` | Stable | Stable plugin API + theme format, daily-drivable on Windows and Linux |

Current status: **0.3.1 released**, working towards 0.4.0. Update this line as milestones are reached.

## Layout

Cargo workspace. Each crate in `crates/<dir>` is published as `wisp-<dir>`
(e.g. `crates/core` is `wisp-core`). The GUI binary is `wisp`, and the
terminal one is `wisp-cli`.

- `crates/core`: Discord protocol (gateway, REST, models, state store, auth). No UI code.
- `crates/voice`: voice connection, encryption, DAVE (later)
- `crates/media`: audio/video devices, codecs, screen capture (later)
- `crates/plugin`: plugin host and plugin API
- `crates/cli`: terminal frontend for testing `core`
- `crates/app`: the iced GUI

## Stack

- Async: `tokio`
- Gateway: `tokio-tungstenite`. REST: `reqwest`. Models: hand-written `serde` structs with lenient defaults
  (user-account payloads differ from the bot ones that `twilight-model` expects)
- GUI: `iced`, styled from TOML theme tokens. No hard-coded colours in widgets
- Token storage: `keyring`

## Commands

```sh
cargo build
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --all
```

Run `fmt`, `clippy` and `test` before calling work done.

## Code rules

- **Comments:** don't overdo them. Only write a comment where someone would
  actually need it to understand the code (a non-obvious why, a protocol
  quirk, a workaround). No comments that restate what the code does, and no
  commented-out code.
- Keep the crate boundaries: `core` never depends on UI or media crates, and
  UI never talks to the network directly.
- Platform-specific code goes behind a trait with one implementation per OS
  (`#[cfg(target_os = "...")]`). Don't add Windows-only or Linux-only code
  outside of that.
- Errors: `thiserror` in library crates, `anyhow` in binaries. No `unwrap()`
  outside tests unless it's a true invariant.
- Real-time audio/video work never runs on the UI thread.

## Documentation

Document the project as you write it, in the same change as the code. Never
leave it for later.

- `README.md`: what the project is, how to build and run it, current status
  (create it with the first code)
- `docs/`:
  - `architecture.md`: crates, data flow, threading
  - `protocol-notes.md`: Discord behaviour that isn't in the official docs
    (user-only gateway events, lazy guild subscriptions, remote auth, voice
    details). Write down every quirk you discover; this is the most valuable doc.
  - `themes.md`: theme file format reference, with every token
  - `plugins.md`: plugin API reference and a how-to for writing one
  - `platforms.md`: Windows/Linux differences, dependencies, known issues
- Rustdoc (`///`) on public items of library crates: short, and focused on what
  a caller needs to know. This is documentation, not comments, but keep it lean.
- `CHANGELOG.md` ([Keep a Changelog](https://keepachangelog.com)), updated
  from Conventional Commits at each release
- Tick checkboxes in [PLAN.md](PLAN.md) and update the roadmap status above
  when work lands. If a decision changes, update PLAN.md too.

## Writing style

Everything you write (commits, PRs, issues, docs, comments, replies) should
read like a person wrote it. Write plainly and get to the point.

- No em dashes (—). Use a comma, a colon, parentheses, or a new sentence.
- No filler or hype: "robust", "seamless", "comprehensive", "leverage",
  "delve", "streamline", "cutting-edge", "powerful", "elevate", "game-changer".
- No padding phrases: "It's worth noting that", "In summary", "Let's dive in",
  "This ensures that", "Great question", "I hope this helps".
- Avoid stock patterns: "not just X, but Y", forcing things into lists of
  three, ending with a one-line moral or summary.
- Don't overuse bullet lists, bold or headings. A short paragraph is often better.
- No emoji in commits, docs or code.
- Say what changed and why, specifically. "fix(gateway): resend identify after
  invalid session" beats "Improve gateway reliability".
- Don't over-hedge or over-apologize. If you're unsure, say so once.

## Security

- Never log, print or commit the Discord token, and never put it in error
  messages.
- Plugins never get access to the token. All plugin API calls go through the host.
- Keep request rates reasonable and don't add automated or bulk actions.
  Third-party clients already break Discord's ToS, so don't make the ban risk worse.
- Treat everything from Discord (message text, names, filenames, URLs) as
  untrusted input. Never pass it to a shell, never print it to a terminal
  without stripping control characters, and never use it to build file paths.

## Reviews

Check for bugs and security problems regularly, not only when something
breaks:

- Before every release, and at least once per milestone, go through the code
  added since the last review. Look for correctness bugs, panics on untrusted
  input, token leaks (logs, errors, `Debug`), injection (terminal escapes,
  paths), unbounded memory growth and missing rate limiting.
- `cargo audit` runs in CI. Every ignored advisory needs a reason in
  `.cargo/audit.toml`.
- Fix what you find in its own `fix:` commit, add a test for it, and note
  anything security-related in the changelog.

## Bugs go through GitHub issues

Every bug gets an issue before it's fixed, whether it was reported, found in
a review or hit while testing:

1. Open it with `gh issue create --label bug`, assigned to whoever will fix
   it (`--assignee @me` for yourself). Describe what happens, how to
   reproduce it, and the cause once it's known. Keep tokens, account details
   and private message content out of it.
2. Fix it on a branch named `fix/<issue number>-<short-name>`
   (e.g. `fix/12-ready-too-big`).
3. End the fix commit's body with `Fixes #<issue number>`, so the issue
   closes when the commit lands on `main`.
4. Mention the issue number in the changelog entry.

Open questions and unverified protocol behaviour aren't bugs; they go in
`docs/protocol-notes.md` or PLAN.md's open questions instead.

## Git

- **No AI attribution** in commits, PRs or issues: no `Co-Authored-By` lines
  for AI models, no "generated with"/"AI-assisted" notes, no tool links.
  Write messages as normal human-authored messages.
- Only commit or push when asked.
- Commit messages follow [Conventional Commits](https://www.conventionalcommits.org):
  `<type>(<optional scope>): <description>`
  - Types: `feat`, `fix`, `refactor`, `perf`, `docs`, `test`, `build`, `ci`,
    `chore`, `style`, `revert`
  - Scope is the crate or area when it helps: `feat(gateway): resume after disconnect`,
    `fix(app): message list jumps on image load`
  - Description: imperative, lowercase, no trailing period
  - Body only when the why isn't obvious
  - Breaking changes: `!` after the type/scope (`feat(plugin)!: ...`) and/or a
    `BREAKING CHANGE:` footer

## Versioning

[Semantic Versioning](https://semver.org): `MAJOR.MINOR.PATCH`.

- `MAJOR`: breaking changes (e.g. to the plugin API or the theme file format)
- `MINOR`: new features, backwards compatible
- `PATCH`: bug fixes only
- While below `1.0.0`, breaking changes bump `MINOR` and everything else bumps `PATCH`.
- Version bumps follow the commit types: `feat` gives `MINOR`, `fix`/`perf`
  give `PATCH`, and any breaking change gives `MAJOR`.
- The plugin API and theme format carry their own version, so users can tell
  when their plugins or themes need updating.
- Every release gets an annotated git tag `vMAJOR.MINOR.PATCH`, pushed to
  GitHub. Release steps: set the version in the root `Cargo.toml`, move
  `[Unreleased]` in CHANGELOG.md to the new version with the date and update
  the compare links, commit as `chore(release): vX.Y.Z`, tag that commit, push the commit and the
  tag, then create a GitHub release from the tag (`gh release create`) with
  notes based on the changelog entry.
- Only cut a release when asked (usually when a milestone is done).
