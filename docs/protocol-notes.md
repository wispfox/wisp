# Protocol notes

Discord behaviour we depend on that isn't in the official (bot-focused) docs,
or that differs for user accounts. Add to this whenever you find something.
Mark anything not yet confirmed against the real service as **unverified**.

## Gateway

- URL: `wss://gateway.discord.gg/?v=9&encoding=json&compress=zlib-stream`. The
  official client uses API v9, so we do too.
- **Transport compression is needed.** Observed 2026-11-29: an account's
  READY was 19.5 MB of JSON in a single WebSocket frame, over tungstenite's
  16 MB frame limit, so the connection failed and retried forever. With
  `compress=zlib-stream` the whole connection is one zlib stream: payloads
  arrive as binary frames, the last frame of each payload ends with
  `00 00 ff ff`, and one decompression context has to be kept for the whole
  connection (a resumed connection starts a new one). The hello is
  compressed too. Verified on 2026-11-29: a full login with the 19.5 MB
  READY account works, as do the hello and the close after a bad token.
- User accounts identify without `intents`. We send `capabilities: 0`,
  `compress: false` and a `properties` object.
- Per docs.discord.food, official clients always send these `properties`:
  `os` (`Windows`, `Linux`, `Mac OS X`), `browser`, `browser_user_agent` (should
  match the User-Agent header), `browser_version`, `client_build_number`,
  `release_channel`, `system_locale`, `client_app_state`. We send all of them
  truthfully (`browser: "Wisp"`, our own version and user agent) except
  `client_build_number`, since the only valid values are Discord's own builds.
- **Observed 2026-11-28:** with only `os` (lowercase), `browser` and `device`
  in `properties`, a valid token got hello but no READY and no close (silence
  for over 30s). A bad token is closed with 4004 right away.
- **Verified 2026-11-28:** with the full `properties` set, READY arrives,
  followed by live `MESSAGE_CREATE` events.
- READY guilds come either in the legacy shape (`name` and `channels` at the
  top level) or, with newer capability flags, with the name nested under
  `properties`. `model::Guild` handles both. With `capabilities: 0`, server
  names and channels show correctly (verified 2026-11-28; which of the two
  shapes was used wasn't logged).
- Channels inside READY guilds have no `guild_id`; we fill it in after parsing.
- DMs come in READY as `private_channels`, carrying either full `recipients`
  or just `recipient_ids` depending on capabilities. With `capabilities: 0`
  they carry full `recipients`, since DM names show correctly (verified
  2026-11-28).
- Close codes we act on: 4004 (token rejected) and 4010 to 4014 (sharding,
  API version, intents) are fatal. 4007 (invalid sequence) and 4009 (session
  timed out) need a fresh identify. Everything else is resumed.
- Resuming: connect to READY's `resume_gateway_url` (plus `?v=9&encoding=json`)
  and send op 6 `{ token, session_id, seq }` instead of identify. Discord replays
  missed events and then sends `RESUMED`. Op 9 (invalid session) carries a
  boolean saying whether resuming is still possible.
- Closing with 1000 or 1001 ends the session; we close with 4000 when we want
  to resume.
- With `capabilities: 0`, READY guilds include `roles`, `members` (at least
  the current user, so our own roles are known) and `voice_states`: role-only
  channels and voice members show correctly (verified 2026-11-28). The store
  also reads `merged_members` in case a payload uses it.
- **Verified 2026-11-28:** a forced reconnect resumes the session, and
  MESSAGE_UPDATE, MESSAGE_DELETE, reaction and VOICE_STATE_UPDATE events arrive
  for a user account with `capabilities: 0`.
- The first heartbeat is sent after `heartbeat_interval * random(0..1)`.

## QR login (remote auth)

Gateway: `wss://remote-auth-gateway.discord.gg/?v=2`. Requires the header
`Origin: https://discord.com`. All messages are JSON with a string `op`.

1. Server: `hello { heartbeat_interval, timeout_ms }`. Send
   `{"op":"heartbeat"}` every interval. The whole login must finish within
   `timeout_ms`.
2. Client: `init { encoded_public_key }`: an RSA-2048 public key, SPKI DER,
   standard base64.
3. Server: `nonce_proof { encrypted_nonce }`. Decrypt with RSA-OAEP (SHA-256).
4. Client: `nonce_proof { proof }`: SHA-256 of the decrypted nonce, base64url
   without padding.
5. Server: `pending_remote_init { fingerprint }`. The QR code is
   `https://discord.com/ra/<fingerprint>`.
6. Server (after scan): `pending_ticket { encrypted_user_payload }`. Decrypts
   to `id:discriminator:avatar_hash:username`.
7. Server (after the user confirms): `pending_login { ticket }`.
8. Client: `POST /api/v9/users/@me/remote-auth/login` with `{"ticket": ...}`
   returns `{ encrypted_token }`. Decrypt it with the same key to get the token.
9. Server may send `cancel` if the user declines on the phone.

**Verified 2026-11-28:** the full flow, steps 1 to 8, including a real scan,
the user payload and the ticket exchange. No captcha was asked for. The
`cancel` path (step 9) is untested.

Older docs describe a `finish { encrypted_token }` message instead of steps
7 and 8. We only handle the ticket flow.

**Observed 2026-11-28:** step 8 returned HTTP 400 asking for a captcha after
about four QR logins within an hour. The first two logins needed none. Both
clients save the token, so they don't log in on every run.

## Captchas

Discord's official docs don't cover this, and neither does docs.discord.food.
What we implement, based on how Discord's API is commonly known to behave:

- A request that needs a captcha fails with HTTP 400 and a JSON body with
  `captcha_key` (e.g. `["captcha-required"]`), `captcha_sitekey`,
  `captcha_service` (`hcaptcha`), and sometimes `captcha_rqdata`,
  `captcha_rqtoken` and `captcha_session_id`. **Unverified**: the body we saw
  mentioned a captcha, but we didn't log its fields. `wisp_core=debug`
  now logs the parsed challenge (it holds no account secrets).
- The client shows hCaptcha with the site key, passing `rqdata` through
  `hcaptcha.setData` when present.
- The request is retried with headers `X-Captcha-Key` (the solved token),
  `X-Captcha-Rqtoken` and `X-Captcha-Session-Id`. **Unverified.**
- Verified on 2026-12-03: Discord's hCaptcha site key works on our
  `http://127.0.0.1:<port>` page, and the QR login finishes after solving it.
  (A review had worried that hCaptcha refuses `localhost` for real site
  keys; it doesn't for this one.)

`auth::captcha::Page` serves the captcha on 127.0.0.1 under a random secret
path, only accepts an answer posted with its own `Origin`, has a strict
Content-Security-Policy (only hCaptcha's scripts), and closes after one
answer or 10 minutes. The QR login keeps its key while waiting, so the
ticket exchange can be retried with the answer. After two wrong answers it
gives up.

## Tokens

- Pasting a token taken from another session has been seen to log the account
  out of all sessions. QR login gets a fresh token for this client, and other
  sessions stayed logged in after a QR login (verified 2026-11-28).
- The token from QR login keeps working across runs when saved and reused
  (verified 2026-11-28).

## Emoji

- Shortcodes like `:sob:` are a client feature: the official client replaces
  them before sending, and the API only ever sees the emoji itself or
  `<:name:id>` / `<a:name:id>` for custom emoji. We do the same
  (`emoji::expand_shortcodes`), skipping code, links and existing markup.
- Discord's shortcode names mostly match GitHub's (the `emojis` crate). Known
  differences are mapped in `emoji::DISCORD_NAMES` (`slight_smile`,
  `upside_down`, `hugging`, ...). Common names verified on 2026-11-29; the
  list is from memory and not complete, so add to it when a name doesn't
  work.
- READY guilds include `emojis` (`id`, `name`, `animated`, `available`,
  `roles`); `GUILD_EMOJIS_UPDATE` sends the full new list. The current user
  has `premium_type` (0 or missing: no Nitro, 1 Classic, 2 Nitro, 3 Basic).
- Who may use what, as the official client enforces it: without Nitro only
  the current server's emoji and none of its animated ones; with any Nitro
  tier, any server's emoji anywhere. `available: false` emoji and ones
  limited to roles the user lacks can't be used at all. Sending a server's
  own emoji verified on 2026-11-29.
- **Unverified:** whether the official client expands a shortcode in the
  middle of a word. We do, so in `x:x:y` and `1:100:2` the `:x:` and
  `:100:` become emoji. If Discord requires a space or punctuation before
  the opening colon, `expand_shortcodes` should too.

## Mentions

- Mentions are sent as markup in the message text: `<@user_id>`,
  `<@&role_id>`, `<#channel_id>`. `@everyone` and `@here` are sent as plain
  text; whether they ping depends on the sender's permissions. The client
  shows names; the API only ever sees the markup.
- Roles have a `mentionable` flag. Without the Mention Everyone permission
  (`1 << 17`), only mentionable roles ping, and `@everyone`/`@here` don't.
  With it, every role does. The `@everyone` role's id is the guild's id.
- A user client doesn't get a server's member list up front (that needs
  lazy guild subscriptions, planned for 0.5.0), so autocomplete only offers
  people seen in messages, DMs and voice states. Mentioning someone else
  works if you type their id markup, but Wisp doesn't help with that yet.
- Not verified against the official client: whether it limits `#` to text
  channels or offers voice channels too. We offer both, since `<#id>` works
  for either.

## Uploads

- Files go with the message itself: `POST /channels/{id}/messages` as
  `multipart/form-data`, with a `payload_json` part (the usual message JSON
  plus `"attachments": [{"id": 0, "filename": "cat.png"}, ...]`) and one
  `files[n]` part per file, where `n` matches the attachment's `id`.
- At most 10 files per message. Size limits per file, as of 2026: 10 MB
  without Nitro, 50 MB with Nitro Basic (and Classic), 500 MB with Nitro;
  server boosts can raise them. We check the user's own limit before
  uploading so a big file doesn't upload just to be refused; Discord
  answers anything over the real limit with 413 or error 40005.
- The part's `Content-Type` is set from the file extension. Discord seems to
  use it to decide whether to show an image, video or audio player.
- Not verified yet (2026-12-03): the exact limits for Nitro Classic, and how
  a rate-limited upload behaves (we rebuild the request and send the files
  again).

## CDN

- Avatars: `cdn.discordapp.com/avatars/<user id>/<hash>.png?size=<n>`. Hashes
  starting with `a_` are animated; asking for `.png` gives a still image.
- Users without an avatar get `/embed/avatars/<index>.png`. On the new
  username system (discriminator `0`) the index is `(user id >> 22) % 6`,
  otherwise `discriminator % 5`.
- Server icons: `/icons/<guild id>/<hash>.png`; custom emoji: `/emojis/<id>.png`
  (also for animated ones).
- `size` has to be a power of two from 16 to 4096.
- Attachments have a `proxy_url` on `media.discordapp.net` that resizes with
  `width` and `height` query parameters, keeping the signed `ex`, `is` and `hm`
  parameters that are already there.
- Verified on 2026-11-29: avatars, server icons, attachment previews and
  custom emoji load in the app with these URLs.

## Embeds

- Link previews usually aren't in `MESSAGE_CREATE`. Discord unfurls the link
  afterwards and sends a `MESSAGE_UPDATE` with only `id`, `channel_id`,
  `guild_id` and `embeds` (no `content`, no `edited_timestamp`), so an
  update without `content` mustn't clear it, and an update with `embeds`
  replaces the whole list.
- Every embed image (`image`, `thumbnail`, `author.icon_url`,
  `footer.icon_url`) comes with a `proxy_url` on `images-ext-<n>.discordapp.net`
  (`n` is a small number, 1 and 2 seen so far), which takes the same `width`
  and `height` parameters as `media.discordapp.net`. Images uploaded to
  Discord itself proxy through `media.discordapp.net` instead. We only ever
  fetch the proxy: the original `url` is on the linked site, and fetching it
  would tell that site the user's IP address.
- `type` is `rich` for bot embeds and `image`, `gifv`, `video`, `link` or
  `article` for previews. For `image` and `gifv` previews the picture is in
  `thumbnail`, not `image`, and the official client shows it big with no
  card. Videos also put their preview frame in `thumbnail`.
- `color` is an integer `0xRRGGBB`; it's left out (not `0`) when unset, but
  we treat `0` as unset too.
- Not verified against live traffic yet (2026-11-29): everything in this
  section is what the client is built to expect. Open points are the exact set of
  `images-ext` host numbers, and whether `width`/`height` are always present
  on proxied embed media (without them we don't show the image, since the
  size is needed to reserve space).

## REST rate limits

- Responses carry `X-RateLimit-Bucket` (a hash shared by routes with the same
  limit), `X-RateLimit-Remaining` and `X-RateLimit-Reset-After` (seconds).
- Limits are per bucket and per "major parameter": the channel, guild or
  webhook id in the path. Two channels with the same bucket hash don't share
  a limit.
- A 429 body has `retry_after` (seconds) and `global`. The
  `X-RateLimit-Global` header also marks global limits, which apply to every
  route.
