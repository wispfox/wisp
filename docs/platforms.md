# Platforms

Wispcord targets Windows and Linux (X11 and Wayland) equally. See the
cross-platform table in [PLAN.md](../PLAN.md) for the full plan.

## Terminal client (0.1.0)

The terminal client has no platform-specific code and no system library
dependencies (TLS is rustls, not OpenSSL).

- **QR code display:** needs a terminal with Unicode block characters and a
  monospace font. Windows Terminal and common Linux terminals work. The legacy
  Windows console (`conhost`) may render it badly. The QR code is drawn for a
  dark background by default; use `--light-terminal` otherwise.
- **Hidden token input** (`--token`) uses `rpassword`, which works on both.
