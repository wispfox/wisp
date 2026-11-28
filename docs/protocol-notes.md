# Protocol notes

Discord behaviour we depend on that isn't in the official (bot-focused) docs,
or that differs for user accounts. Add to this whenever you find something.
Mark anything not yet confirmed against the real service as **unverified**.

## Gateway

- URL: `wss://gateway.discord.gg/?v=9&encoding=json`. The official client uses
  API v9, so we do too.
- User accounts identify without `intents`. We send `capabilities: 0`,
  `compress: false` and `properties { os, browser: "Wispcord", device: "" }`.
- With `capabilities: 0`, READY guilds are expected to be the legacy shape
  (`name` and `channels` at the top level). Newer capability flags nest the
  name under `properties`. `model::Guild` handles both. **Unverified.**
- Channels inside READY guilds have no `guild_id`; we fill it in after parsing.
- DMs come in READY as `private_channels`. Depending on capabilities they
  carry either full `recipients` or just `recipient_ids`. **Unverified** which
  one capabilities 0 gives.
- Close code 4004 means the token was rejected.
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

**Verified 2026-11-28:** steps 1 to 5 (hello, init, nonce proof, QR fingerprint). Steps 6 to 9 still need a real scan.

Older docs describe a `finish { encrypted_token }` message instead of steps
7 and 8. We only handle the ticket flow.

**Unverified:** whether step 8 sometimes returns a captcha challenge. If it
does, we currently show an error.

## Tokens

- Pasting a token taken from another session has been seen to log the account
  out of all sessions. QR login gets a fresh token for this client, which is
  expected to avoid that. **Unverified.**
