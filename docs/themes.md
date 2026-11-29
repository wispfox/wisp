# Themes

Every colour and size in the GUI comes from a theme file. The built-in theme
is [`crates/app/themes/discord-dark.toml`](../crates/app/themes/discord-dark.toml).

To change it, copy that file to `theme.toml` in your config folder and edit
it. The app reads it on startup (live reloading comes in 0.6.0).

| Platform | Path |
|---|---|
| Windows | `%APPDATA%\wispcord\config\theme.toml` |
| Linux | `~/.config/wispcord/theme.toml` (or `$XDG_CONFIG_HOME/wispcord/theme.toml`) |

If the file can't be read or isn't valid, the app uses the built-in theme
and shows the reason in a notice above the messages.

## Format version

`format = 1` is the only format this version reads. The number goes up when
a change would break existing theme files, so a theme written for another
format is rejected instead of half-working. New optional tokens don't change
the number.

## Tokens

All colours are `"#rrggbb"` or `"#rrggbbaa"`. Every token is required unless the
table says it's optional. Optional tokens were added after format 1 came out,
so older theme files keep working.

| Token | Used for |
|---|---|
| `name` | Shown nowhere yet, used as the iced theme name |
| `format` | Theme format version, see above |
| `colors.rail` | Server list on the far left, login background |
| `colors.sidebar` | Channel list, login card |
| `colors.user_panel` | Your name and status at the bottom of the channel list |
| `colors.chat` | Message area, server icons that aren't selected |
| `colors.input` | Message box, reactions |
| `colors.hover` | Channel entries under the mouse |
| `colors.selected` | The open channel, your own reactions, separators |
| `colors.text` | Normal text |
| `colors.text_strong` | Names, headers, selected entries |
| `colors.text_muted` | Timestamps, hints, category names |
| `colors.accent` | Selected server, buttons, attachment names |
| `colors.accent_text` | Text on accent and danger backgrounds |
| `colors.danger` | Errors and notices |
| `colors.warning` | "Reconnecting" status |
| `colors.success` | "Online" status |
| `colors.qr_cell` | QR code squares |
| `colors.qr_background` | Behind the QR code. Keep it much lighter than `qr_cell`, or phones can't scan it |
| `colors.link` | Links in messages. Optional, defaults to `#00a8fc` |
| `colors.mention` | Text of @mentions, #channel mentions and @everyone. Optional, defaults to `#c9cdfb` |
| `colors.mention_background` | Behind mentions. Optional, defaults to `#5865f24d` |
| `shape.radius` | Corner radius for panels, buttons and inputs |
| `shape.server_icon` | Size of server icons |
| `shape.rail_width` | Width of the server list |
| `shape.sidebar_width` | Width of the channel list |
| `text.size` | Message text |
| `text.small` | Timestamps, hints, buttons |
| `text.header` | Channel and server headers |
