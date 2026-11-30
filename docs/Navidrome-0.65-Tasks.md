# Navidrome 0.65 tasks — player keys, login sync, download formats

Tracking document for the Navidrome v0.65.0 work. Context first, then the
implementation tasks and their acceptance criteria.

## Context

Navidrome v0.65.0 added **sign-in with revocable player keys**: a compatible
OpenSubsonic player can authenticate with `apiKey=<key>` instead of a
username/password pair, each player can have its own key, and keys can be
revoked at any time.

- Release notes: <https://www.navidrome.org/blog/2026/11/29/navidrome-v0-65-0/>
- Implementation PR: <https://github.com/navidrome/navidrome/pull/6219>
- OpenSubsonic extension: <https://opensubsonic.github.io/docs/extensions/apikeyauth/>
- `tokenInfo` endpoint: <https://opensubsonic.github.io/docs/endpoints/tokeninfo/>

The same release also made explicit download formats take priority over the
player's forced transcoding settings
(<https://github.com/navidrome/navidrome/pull/6446>), which the download-format
tasks below build on.

Protocol facts used by this work:

- The extension name advertised by `getOpenSubsonicExtensions` is
  `apiKeyAuthentication`, version 1.
- The key is sent as the `apiKey` query parameter together with `v`, `c` and
  `f`; `u`, `p`, `t`, `s` and `jwt` must **not** be sent (the server answers
  error 43 for mixed mechanisms).
- Invalid keys answer error 44; unsupported mechanisms answer 42; token auth
  unsupported answers 41.
- `tokenInfo` returns `{ "tokenInfo": { "username": … } }` for the key's owner.

## Task A — API-key sign-in on the login page

- [x] Add an `API key` login mode (toggle with `F3` or by clicking the
  `Password` / `API key` selector; `Tab` skips the hidden Username field).
- [x] In API-key mode ask only for **Server URL** + **API key**; resolve the
  username through `tokenInfo` and store it with the account.
- [x] Gate the mode on the `apiKeyAuthentication` OpenSubsonic extension so
  unsupported servers produce a clear error instead of a raw auth failure.
- [x] Persist the auth mode in `accounts.json` (backward-compatible
  `auth: "password" | "apikey"` field; the encrypted secret column stores the
  password or key).
- [x] Keep password login, Add Account, account switching and F2 offline login
  working; F2 stays password-only (an API-key account is known only after its
  first successful login).
- [x] Never log the key: transport errors strip the request URL (`reqwest`
  errors would otherwise echo the `apiKey` query parameter).

Acceptance: with a Navidrome ≥ 0.65 server, create a player key under
**Settings → Players & API keys**, sign in with only the server URL and key,
and reach the library; an invalid/revoked key or an older server leaves the
form open with an explanatory error and stores nothing.

## Task B — Full library sync after a successful login

- [x] A successful **online interactive login** triggers one full
  (`SyncMode::All`) library sync from the daemon.
- [x] Startup/reconnect passes stay incremental; the periodic deep pass is
  already handled by `full_sync_due`.

Acceptance: after signing in to a fresh account, the sync progress reaches
every artist/album rather than only changed rows; restarting the daemon with a
stored account performs one incremental pass.

## Task C — Download format setting

- [x] Add a `Download format` row to the `Ctrl-,` settings overlay with
  **Original**, **MP3 128 / 192 / 320 kbps**, **Opus 128 / 256 / 320 kbps**;
  Enter cycles forward, `h`/`l` steps in either direction.
- [x] Persist the choice in the playback settings document
  (`download_format`, default `original`) and show it after restarts.
- [x] Apply it to every download entry point (`:download`, Alt download,
  album/artist rules): Original keeps the `/rest/download` original bytes;
  transcoded profiles use `/rest/stream?format=…&maxBitRate=…`.
- [x] Record the requested profile in the existing `media.quality` column
  (`"original"` or `"download:mp3:320"`, …) and use the matching file
  extension. No database migration is needed.

Acceptance: downloading a track with MP3 320 selected writes an `.mp3` blob and
`download:mp3:320` quality; switching to Original writes the original suffix
and `original`; changing only the stream-quality settings does not affect
downloads.

## Task D — Download format upgrade / reconciliation

When the format changes, already-downloaded content must be brought in line
with the new setting without losing playable copies on failure.

- [x] Scan only config-tier downloads (`permanent`/`rule`); never touch the
  playback/rolling cache tiers.
- [x] Skip songs whose stored quality already matches; queue the rest for a
  background re-fetch with the configured profile.
- [x] Download first and replace the old blob only after the new bytes land;
  on failure keep the old file and its `done` ledger state.
- [x] Coalesce rapid setting changes into at most one follow-up pass; stop a
  running pass if the account changes; run again on the first successful
  connectivity probe after offline changes.
- [x] Report the result (`Downloads updated to the configured format.` or
  `N updated, M failed; the old copies were kept.`).

Acceptance: start with a 320 kbps file, switch the setting to Original, and the
old file is replaced by the original bytes; switching back to Opus 256
replaces it again; a failed fetch leaves the previous blob playable and the
ledger at `done`.

## Non-goals / follow-ups

- No key generation/revocation inside Musika — that stays in the Navidrome UI.
- No `:download format` / `:download upgrade` command in this pass; the
  settings overlay is the entry point. These can be added later on top of the
  bridge methods.
- Exact transcoded bitrate is server-decided (`maxBitRate` is a cap); the
  stored quality records the requested profile.
- No automatic session logout when a key is revoked mid-session; the next
  request surfaces the auth error and the user signs in again.

## Verification

- `nix develop --command cargo test --lib` — **814 passed**, 13 ignored.
- `nix develop --command cargo test --lib --no-default-features` — **526
  passed**, 12 ignored.
- `nix develop --command cargo check --no-default-features --all-targets` —
  clean.
- `nix develop --command cargo clippy --all-targets -- -D warnings` — clean.
- `nix develop --command cargo fmt --all --check` — clean.
- Loopback coverage: `apiKeyAuthentication` extension gate + `tokenInfo`
  resolution, API-key URL signing (no `u/t/s`), error codes 41–44, transcoded
  `/stream?format=&maxBitRate=` request shape, and a child-process end-to-end
  download scenario (MP3 320 → Original replacement → failed Opus upgrade that
  keeps the old copy).
- Manual smoke test against a real Navidrome ≥ 0.65 instance and the GPUI
  window is still required before release: the suite covers the loopback
  protocol and database paths but does not launch the window or contact a real
  server.
