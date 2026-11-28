# Changelog

All notable changes are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org).

## [Unreleased]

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

[Unreleased]: https://github.com/arctos-afk/wispcord/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/arctos-afk/wispcord/releases/tag/v0.1.0
