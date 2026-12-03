# Platforms

Wisp targets Windows and Linux (X11 and Wayland) equally. See the
cross-platform table in [PLAN.md](../PLAN.md) for the full plan.

## Terminal client (0.1.0)

The terminal client has no platform-specific code and no system library
dependencies (TLS is rustls, not OpenSSL).

- **QR code display:** needs a terminal with Unicode block characters and a
  monospace font. Windows Terminal and common Linux terminals work. The legacy
  Windows console (`conhost`) may render it badly. The QR code is drawn for a
  dark background by default; use `--light-terminal` otherwise.
- **Hidden token input** (`--token`) uses `rpassword`, which works on both.

## Saved login

Both clients store the token with `keyring`: in the Windows Credential
Manager, and through the Secret Service on Linux (GNOME Keyring, KWallet's
Secret Service support, KeePassXC). On Linux without a running Secret Service
the login can't be saved, and you have to log in on every start.

Up to 0.3.1 the entry was saved under the service name `wispcord`; it's now
`wisp`. A login under the old name is moved to the new one the first time
it's loaded (verified on Windows on 2026-11-29, not yet on Linux).

## GUI (0.3.0)

The GUI uses iced with its wgpu renderer (Vulkan, Metal, DX12 or OpenGL),
and falls back to the tiny-skia software renderer when no GPU backend works.

- **Windows:** nothing extra to install. Wisp uses Vulkan or DX12 there and
  leaves OpenGL off: with every backend on, AMD's OpenGL driver crashed at
  startup on a laptop with an AMD and an NVIDIA GPU (#11). Set
  `WGPU_BACKEND` yourself (`vulkan`, `dx12`, `gl`) to override it.
- **Linux:** windowing (winit) loads the X11 or Wayland libraries and
  `libxkbcommon` at runtime, so those need to be installed, as they are on
  any desktop. For hardware rendering you need Vulkan or OpenGL drivers. Not
  tested on Linux yet.
- **Font:** Roboto is bundled and used for the whole interface, so text
  looks the same on both platforms. Characters it doesn't cover (most emoji,
  some scripts) come from system fonts through cosmic-text.

## Attaching files (0.4.0)

- **File dialog:** `rfd` opens the system's own dialog. On Windows that's
  the usual Explorer one. On Linux it goes through the XDG desktop portal
  (`org.freedesktop.portal.FileChooser`), so it works the same on X11 and
  Wayland without GTK, but it needs `xdg-desktop-portal` and a backend for
  your desktop (`-gtk`, `-kde`, `-gnome`, `-wlr`...). Every common desktop
  installs one.
- **Drag and drop:** dropping files on the window attaches them on Windows
  and X11. winit doesn't support drag and drop on Wayland yet, so use the
  attach button there.
