# Wisp

A lightweight native Discord client written in Rust, for Windows and Linux.
No Electron, no web view. Called Wispcord up to version 0.3.1.

> **Important:** Third-party clients, including Wisp, are against Discord's
> Terms of Service. Even though discord rarely bans anyone for using one, the accounts that
> get banned are almost always running stuff like automation or spamming. Wisp however
> only does what the first-party discord client does, which means you *should* be safe.

## Status

The released version is 0.3.1: QR and token login, servers, channels and
DMs (respecting permissions), reading and sending messages with edits,
deletions and reactions, scrolling back through history, typing indicators,
and reconnecting by itself. The terminal client does the same in a terminal.

0.4.0 is in progress on the `feat/rich-content` branch: markdown, images,
embeds, emoji with a picker, mention autocomplete, file uploads, selectable
text, and a Settings page to switch between a Discord-like and a Material
look. What's left is listed under "Where things stand" in
[PLAN.md](PLAN.md).

## Building

You need a stable Rust toolchain, 1.88 or newer ([rustup](https://rustup.rs)).
No system libraries are needed to build on either platform. On Linux the
app uses the desktop portal (`xdg-desktop-portal`) for file dialogs, which
every common desktop has; see [docs/platforms.md](docs/platforms.md).

```sh
cargo build --release
```

## Running the GUI

```sh
cargo run -p wisp-app --release
```

It uses the same saved login as the terminal client. If there's none, it shows
a QR code to scan with the Discord mobile app, or you can paste a token. The
gear next to your name opens Settings, where Appearance switches between the
Discord-like and the Material look. To change colours and sizes yourself,
see [docs/themes.md](docs/themes.md).

## Running the terminal client

```sh
cargo run -p wisp-cli
```

By default it shows a QR code. Scan it with the Discord mobile app
(Settings > Scan QR Code) and confirm on your phone. If the code doesn't scan,
your terminal probably has a light background: run with `--light-terminal`.

The login is saved in the OS credential store (Windows Credential Manager, or
the Secret Service on Linux) and reused next time. Run with `--logout` to
remove it.

To paste a token instead, run with `--token`. The input is hidden. Pasting a
token has been seen to log the account out of other sessions, so QR login is
recommended.

Commands once connected:

| Command | What it does |
|---|---|
| `/servers` | List servers |
| `/channels <n>` | List text channels in server `n` |
| `/dms` | List direct messages |
| `/open <n>` | Open channel `n` from the last list and show recent messages |
| `/more` | Load older messages in the open channel |
| `/reconnect` | Drop the connection and resume it (for testing) |
| `/help` | Show commands |
| `/quit` | Exit |

Anything else is sent to the open channel.

Set `WISP_LOG=debug` (or `trace`) to see protocol logs on stderr. Logs
never contain your token.

## Docs

- [PLAN.md](PLAN.md): roadmap and design decisions
- [docs/architecture.md](docs/architecture.md): how the code is laid out
- [docs/protocol-notes.md](docs/protocol-notes.md): Discord behaviour that isn't officially documented
- [docs/platforms.md](docs/platforms.md): Windows/Linux notes
- [docs/themes.md](docs/themes.md): theme file format
- [CHANGELOG.md](CHANGELOG.md)

## Credits

- Interface icons: [Material Symbols](https://github.com/google/material-design-icons)
  by Google, Apache License 2.0 ([license and list](crates/app/icons/README.md)).
- Interface font: [Roboto](https://github.com/googlefonts/roboto-classic) by
  the Roboto Project Authors, SIL Open Font License 1.1
  ([license](crates/app/fonts/OFL.txt)).
