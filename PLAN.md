# TalkFast – Plan

As of: 2026-12-15. Sources are listed in the appendix. Markers:

- **[Assumption]** – not checked against a source
- **[Unclear]** – source missing or contradictory

## Decisions

| Topic | Decision |
|---|---|
| Accessibility | BITV 2.0 / WCAG 2.1 AA is mandatory. Deliberate limitation: screen readers can read message text only as a whole message (see section 6) |
| UI toolkit | GTK4 + libadwaita (gtk4-rs), see section 2 |
| Target server (company instance) | Nextcloud 35.0.2.2 with Talk 25.0.8 (checked via `status.php`) |
| Real-time on the target server | `notify_push` installed (types `files`, `activities`, `notifications`); external signaling (HPB) active (`spreed.config.signaling.mode = external`); checked via the capabilities |
| IdP integration | Via `user_oidc` (login redirect via `/apps/user_oidc/`) |
| Login | Only method A (Login Flow v2 with SSO) and C (app password). Method B (OIDC directly against the IdP) is deferred: A works with the company IdP, B would need a client ID and bearer validation from the admin and currently creates one session per request (`user_oidc` #1584). Resume only if a policy requires tokens directly from the IdP |
| Minimum version | Nextcloud 33 / Talk 23; the client rejects older servers at login (section 4) |
| UI languages | German and English from M1 |
| Local cache | Allowed, encrypted with SQLCipher; key in the Secret Service (section 5) |
| Accounts | One account at a time |
| Starting conversations | Creating 1:1 and group chats is in scope |
| License | GPL-3.0-or-later |
| App ID | `com.nbarby.TalkFast` (domain `nbarby.com`) |
| Distribution | Decided once the app is ready for publication; until then, packaging only for internal tests |
| Test package | Tarball for x86_64, built on Ubuntu 24.04 (runs on Ubuntu 24.04 and newer), distributed as a GitHub release. A GitHub Actions workflow builds and checks when a release is published; file name contains the tag. Otherwise still no CI |

## 1. Summary and scope

TalkFast is a native desktop client for Linux and only for Nextcloud Talk chat. The goals are startup in under 1 s and little RAM when idle. For comparison: according to its issue #886, the official Electron client typically uses 250–450 MB, in some cases over 1 GB. The client uses neither a browser engine nor a WebView. It runs on x86_64; ARM64 may follow later as an option.

**In scope**
- Login (details in section 3, "Authentication"):
  - Login Flow v2 in the system browser. This also enables SSO via the company identity provider (OIDC/SAML), provided Nextcloud is connected to it.
  - Optionally OAuth 2.0 / OIDC directly against the company IdP with a bearer token.
  - Manual entry of an app password as a fallback.
  - Credentials are stored in the Secret Service.
- Conversation list with unread and mention counters, search and filters
- Chat:
  - Read messages with history and pagination
  - Send messages, reply to messages, mentions with autocomplete
  - Set read marker, mark as unread
- Optional:
  - Reactions
  - Show file attachments (preview, open externally)
  - Edit and delete own messages
- Start new conversations: 1:1 chat with one person, group chat with name and participants (people, possibly groups)
- Desktop notifications, tray icon, own user status (online/away/dnd)
- Local cache for fast startup and reading in offline mode

**Out of scope**
- Calls, video, screen sharing, recordings
- Uploading or sending files: post-release at the earliest, because it needs a WebDAV upload and a share with `shareType=10`
- Creating polls, bots, Matterbridge, breakout rooms
- Moderation: managing conversations (permissions, lobby, password, removing participants afterwards, deleting a conversation). Creating them, however, is in scope.
- Threads (Talk 22+, capability `threads`), accepting federation invitations: beta at the earliest
- End-to-end encryption: Talk chat is not E2E-encrypted on the server side (spreed#1437, open). There is nothing to implement in the client.
- Windows, macOS, mobile

## 2. Technology recommendation

### Recommendation

- Language: **Rust**.
- Structure: a UI-independent core (`talk-core`) plus a UI layer.
- UI toolkit: **GTK4 + libadwaita (gtk4-rs)**. A spike in M0 checks the performance targets with GTK4. If GTK4 clearly misses them, the decision is re-evaluated.

**Why not egui like ZapFast?** Accessibility according to BITV 2.0 / WCAG 2.1 AA is mandatory.

- **GTK4** has the most mature AT-SPI integration on Linux:
  - `GtkAccessibleText` and `gtk_accessible_announce()` since GTK 4.14
  - Improvements for lists in GTK 4.18
- **egui** has AccessKit built in since 0.34. The following is open, however:
  - Whether Orca works reliably with it on Linux is not documented. The egui README only names Windows and macOS.
  - According to the AccessKit repo, the adapters do not yet cover all element types.
  - **[Assumption]** In virtualized lists, messages that are not rendered are missing from the accessibility tree.
- **Chat text:** Fontconfig, color emoji, bidi and IME work in GTK via Pango/HarfBuzz without extra effort. For egui:
  - Color emoji and system fonts only since 0.37 (October 2026)
  - Bidi support is unclear
- **Long lists:**
  - GTK4 recycles widgets with `GtkListView`; `scroll_to` exists since 4.12. Fractal, a Matrix client on GTK4/Rust, shows that this works for chats.
  - For variable row heights, egui only has the third-party crate `egui_virtual_list`.

### Comparison

| Criterion | GTK4/gtk4-rs | egui/eframe | Qt 6 (QML, C++ or cxx-qt) |
|---|---|---|---|
| Accessibility on Linux | most mature (AT-SPI) | AccessKit, Orca behavior **[Unclear]** | AT-SPI bridge with known list bugs (QTBUG-130116) |
| Wayland/X11, fractional scaling | native, `wp_fractional_scale_v1` (open blurriness bugs) | via winit, IME improved since 0.35/0.38 | mature **[Assumption]** |
| Text (emoji, bidi, IME) | solved (Pango) | emoji since 0.37, bidi **[Unclear]** | mature, emoji handling since Qt 6.9 |
| Idle RAM (anecdotes, RSS) | ~100 MB with GPU renderer, ~33 MB with `GSK_RENDERER=cairo` | ~135 MB with GPU | ~30 MB empty Qt Quick app (Qt 5) |
| Idle CPU | event-driven | repaint only when needed, but reports of constant load | event-driven **[Assumption]** |
| Effort | GObject boilerplate (relm4 helps) | fastest to a prototype; breaking changes with each 0.x release | C++ and QML, or cxx-qt before 1.0 |
| Packaging | Flatpak (GNOME runtime) ideal; AppImage cumbersome | a single static binary, easy everywhere **[Assumption]** | KDE runtime; LGPL obligations |

- There are no reliable measurements of startup time and RAM for any stack. M0 measures this itself.
- iced is ruled out: upstream has no accessibility.
- Slint is a fallback option: lowest RAM with software renderer and AccessKit, but a thin ecosystem for chat UIs.

### Crates

Candidates; versions are fixed from crates.io at project start.

| Purpose | Crate |
|---|---|
| Async runtime | `tokio` |
| HTTP | `reqwest` (rustls) |
| JSON | `serde` / `serde_json` |
| Database | `rusqlite` (bundled, possibly SQLCipher) |
| WebSocket for notify_push/HPB | `tokio-tungstenite` |
| Secret Service, also in Flatpak via portal | `oo7` |
| OIDC (discovery, PKCE, ID token validation) | `openidconnect` (builds on `oauth2`; disable redirect following in the HTTP client, SSRF note in the docs) |
| Open system browser | `ashpd` (portal OpenURI), fallback `xdg-open` |
| Notifications | `notify-rust`, portal via `ashpd` |
| Tray (StatusNotifierItem without GTK3) | `ksni` |
| Logging | `tracing` |

- There is no ready-made Rust crate for the Talk API. The API client is written from scratch.
- No third-party code is taken over: Wolkenfunk (`nextcloud-talk-legacy`) is under AGPL-3.0, `sechat-rs` under GPL-3.0 (according to ecosyste.ms, not checked in the repo). Both serve only as a behavioral reference.

## 3. Architecture

### Modules (Cargo workspace)

| Crate | Responsibility |
|---|---|
| `talk-api` | Typed HTTP client for OCS/Talk; returns plain data types; knows capabilities; error mapping (304, 412, 426, 429, 503 maintenance) |
| `talk-auth` | Login methods behind a common interface `Credentials` (Basic with app password or Bearer with refresh); Login Flow v2, OIDC with PKCE, keyring, logout |
| `talk-store` | SQLite cache, migrations, write batching, outbox |
| `talk-sync` | Sync engine: room list, long-poll of the open chat, notify_push/HPB, backoff, online/offline |
| `talk-notify` | Notifications from the Notifications API, dedup, desktop notification, tray badge |
| `talk-core` | Facade: accepts `Command`s, sends `Event`s; encapsulates runtime and threads |
| `talkfast` (app) | UI in the chosen toolkit; view models; keyboard shortcuts; theme; i18n |

### Authentication

`talk-api` only knows `Credentials`. Each request fetches the current auth header from there. This makes the methods interchangeable without changing the rest.

| # | Method | Flow | Requirement on the Nextcloud admin side | Status in the plan |
|---|---|---|---|---|
| A | **Login Flow v2 with SSO** (default) | The system browser opens the Nextcloud login page. It redirects to the company IdP (OIDC via `user_oidc` or SAML via `user_saml`). Afterwards Nextcloud returns an app password. | Nextcloud is connected to the IdP; app passwords or Login Flow are allowed. Optionally `allow_multiple_user_backends=0` for direct redirect without a selection page. | M1 |
| B | **OAuth 2.0 / OIDC directly against the company IdP** (optional) | Authorization Code + PKCE, system browser, loopback redirect `http://127.0.0.1:<free port>` per RFC 8252. The client sends the access token as `Authorization: Bearer` to the OCS API. Refresh token in the keyring; renewal before expiry in the backend. | IdP: public client (without secret) with loopback redirect; audience mapper that writes the Nextcloud client ID into `aud`. Nextcloud: `user_oidc` from 5.0.3 (validation of `iss`/`aud`/`azp`), provider with `check-bearer=1`, optionally `bearer-provisioning=1`; for opaque tokens `userinfo_bearer_validation`. | M2, experimental, behind a setting |
| C | **Manual app password** | The user creates it in the Nextcloud settings and enters it. | Creation of app tokens allowed (`auth_can_create_app_token`). | M1, fallback |

Assessment:

- **A is the recommendation.** The Nextcloud desktop sync app uses the same path for SSO (since version 2.6).
  - The app password does not depend on the lifetime of the IdP token. This is stable for long-polling.
  - Downside: if the company locks an account in the IdP, the app password stays valid until it is revoked in Nextcloud **[Assumption: depends on the user_oidc configuration, check]**. Nextcloud deletes unused app passwords after 365 days (`token_auth_token_retention`).
- **B truly binds the session to the IdP**, but currently has a serious drawback:
  - According to `user_oidc` issue #1584 (open), each bearer request creates its own session and a remember-me token. With chat polling, this constantly creates new entries under "Devices & sessions".
  - Further open issues: #1672 (parallel first request of a user not yet created → 500), #1255 (no groups with bearer provisioning).
  - According to `user_oidc` PR #1221, bearer applies only to OCS endpoints, not to other routes. Talk uses OCS. For file previews (`/index.php/core/preview`) this is **[Unclear]**.
  - Therefore: enable B for production only once #1584 is fixed or a test with the company server shows that it is acceptable.
- **Nextcloud's own OAuth2 server** (`oauth2` app) is **not** used. According to the admin docs, it supports no PKCE and only confidential clients. A desktop client cannot keep its secret secret. PKCE PRs are open (server#59930, #67563).

Flow in the UI:

1. Enter the server URL (or preset via configuration, see Open items, no. 3).
2. The client reads `status.php` and the capabilities.
3. If the company IdP is configured, the client offers "Sign in with company account", otherwise Login Flow v2.
4. Fallback link "Enter app password".

Logout:

- A/C: `DELETE /ocs/v2.php/core/apppassword`.
- B: token revocation at the IdP, if it offers a revocation endpoint (from discovery), and local deletion.
- If the server call fails, local data is deleted anyway.

Security:

- The loopback listener binds only to `127.0.0.1`, accepts exactly one callback and checks `state`.
- No embedded browser (RFC 8252 §8.12).
- Tokens never appear in logs.

### Threading model

- **UI thread:**
  - It only does rendering and applying events to view models.
  - It never does network or file I/O and never blocking SQLite access.
- **Backend thread:**
  - It has its own tokio runtime (multi-thread, small).
  - Sync, HTTP, WebSocket and notifications run there as tasks.
- **DB thread:**
  - A dedicated thread with access to `rusqlite`; the rest reaches it via a channel.
  - Reads go through a second, read-only connection (WAL mode).
  - Writes happen in batches within one transaction. Without batching, ZapFast wrote 15 times the size of the archive.
- **Communication:** exclusively via channels.
  - `Command` (UI → core): e.g. `OpenRoom`, `Send`, `LoadOlder`, `MarkRead`.
  - `Event` (core → UI): e.g. `RoomsChanged`, `MessagesAppended`, `SyncState`.
  - Each event wakes the UI (`glib::MainContext` or `ctx.request_repaint()`).
  - Protocol types do not reach views.
- **Cold start:**
  - The window renders immediately from the SQLite snapshot: room list and the last N messages of the most recently open room.
  - The network sync starts in parallel. It never waits for the UI, and the UI never waits for it.

### Data flow

```
Server ──HTTP/WS──▶ talk-sync ──▶ talk-store (SQLite, Batch) ──▶ Event ──▶ UI view model ──▶ Render
UI ──Command──▶ talk-core ──▶ Outbox (SQLite) ──▶ talk-api POST ──▶ Confirmation (referenceId) ──▶ Event
```

### Sync strategy

Tiered, selected via capabilities and reachability.

1. **Baseline, always works:**
   - Long-poll on the **open** chat:
     - `lookIntoFuture=1`
     - `timeout=30`: the docs state max. 60, the code limits it to 30 (see section 9).
     - `limit=100`, `setReadMarker=0`, `noStatusUpdate` see below
   - Room list:
     - incremental with `modifiedSince`, from the header `X-Nextcloud-Talk-Modified-Before`
     - a full query at regular intervals, because deltas do not deliver deletions
   - Intervals from reference clients:
     - Wolkenfunk: room list incremental every 10 s, full every 60 s
     - talk-android: backoff 1 s → 60 s
     - **[Assumption]** These values are acceptable for server load. Measure in the beta test.
2. **notify_push, if installed** (capability `notify_push`):
   - One WebSocket with login via app password.
   - `notify_notification` is immediately followed by a notifications fetch plus a room list delta, debounced at about 300 ms as in Wolkenfunk.
   - Room list polling then drops to a safety net.
   - notify_push itself does not deliver chat events.
3. **HPB WebSocket: deferred** (checked against spreed `main`@01b76dd and nextcloud-spreed-signaling `master`@417d781):
   - A connection with only `hello` receives, per user, only `roomlist` events `invite`/`disinvite`. Messages and room updates only go to sessions that have joined the room (`server/room.go` `publishLocal`, `server/backend_server.go`; spreed `lib/Signaling/Listener.php`).
   - Joining each room needs its own connection and a Talk session. An active session suppresses notifications for the room (spreed `lib/Chat/Notifier.php`, `SESSION_TIMEOUT` 30 s).
   - Real-time for the room list is therefore not achievable; notify_push plus polling remains. HPB would only be useful for the open chat (instead of long-poll) and for typing indicators.
4. **Error case:**
   - After about 20 s without a response, the connection counts as stale and is re-established.
   - Gaps are backfilled; above 500 messages, the room's cache is discarded.
   - Both values come from Wolkenfunk **[Assumption: transferable]**.
   - The network status comes via the NetworkManager/portal signal **[Assumption: available]**.

**Presence:**

- `noStatusUpdate=1` for all background requests.
- Only user activity sets the status "online": window focused and input.
- This prevents the online status from becoming permanent.

## 4. Talk API endpoints

Prefixes:

- **v1** = `/ocs/v2.php/apps/spreed/api/v1`
- **v4** = `/ocs/v2.php/apps/spreed/api/v4`

All OCS calls:

- Header `OCS-APIRequest: true`
- `Accept: application/json`
- Basic auth with login name and app password, with method B `Authorization: Bearer <access token>`

| Purpose | Method + path | Notes / capability |
|---|---|---|
| Start login | `POST /index.php/login/v2` | Returns `login` URL (open in browser) and `poll.token`/`poll.endpoint` |
| Poll login | `POST {poll.endpoint}` with `token` | 404 until done, 200 exactly once with `server`, `loginName`, `appPassword`; token valid for 20 min |
| Logout | `DELETE /ocs/v2.php/core/apppassword` | On error, delete locally anyway |
| Server status | `GET /status.php` | Reachability, version, maintenance mode before login |
| OIDC discovery (method B) | `GET {issuer}/.well-known/openid-configuration` | At the company IdP: authorization, token, possibly revocation endpoint |
| OIDC token (method B) | `POST {token_endpoint}` | `grant_type=authorization_code` with `code_verifier`, or `refresh_token` |
| Capabilities | `GET /ocs/v2.php/cloud/capabilities` | Section `spreed` (features, `config.chat.max-length`, `read-privacy`, `typing-privacy`, `config.signaling.mode`), `notify_push` |
| Conversation list | `GET v4/room` | `modifiedSince`, `noStatusUpdate=1`, `includeStatus=1`; header `X-Nextcloud-Talk-Hash` (if it changes, reload capabilities), `X-Nextcloud-Talk-Modified-Before`, `X-Nextcloud-Talk-Federation-Invites` |
| Single conversation | `GET v4/room/{token}` | Brute-force protection on many 404s |
| Messages (history) | `GET v1/chat/{token}` with `lookIntoFuture=0` | `limit` ≤ 200, `lastKnownMessageId`, header `X-Chat-Last-Given` as next offset; 304 = nothing older |
| Messages (new, long-poll) | `GET v1/chat/{token}` with `lookIntoFuture=1` | `timeout` ≤ 30 (code), `setReadMarker=0`, `markNotificationsAsRead` (`chat-keep-notifications`); 304 = nothing new; 412 = lobby; header `X-Chat-Last-Common-Read` (`chat-read-status`) |
| Context around message | `GET v1/chat/{token}/{messageId}/context` | Jump to reply/search hit; `chat-get-context`, `limit` ≤ 100 per direction |
| Send | `POST v1/chat/{token}` | `message`, `replyTo`, `referenceId` (random SHA-256 value for dedup/outbox), `silent` (`silent-send`); 413 above `max-length` |
| Edit | `PUT v1/chat/{token}/{messageId}` | `edit-messages`; only within 24 h |
| Delete | `DELETE v1/chat/{token}/{messageId}` | 6 h limit, no limit with `delete-messages-unlimited` |
| Mark as read | `POST v1/chat/{token}/read` | `lastReadMessage`; `chat-read-marker` |
| Mark as unread | `DELETE v1/chat/{token}/read` | `chat-unread` |
| Reactions | `GET`/`POST`/`DELETE v1/reaction/{token}/{messageId}` | Param `reaction`; `reactions` |
| Mentions | `GET v1/chat/{token}/mentions` | `search`, `limit`; in the text, use `mentionId` instead of `id` |
| Participants | `GET v4/room/{token}/participants` | `includeStatus=1`; only for mention context/info |
| Notification level | `POST v4/room/{token}/notify` | `level` 0–3 |
| Create conversation | `POST v4/room` | `roomType` 1 (1:1, `invite` = user ID) or 2 (group, `roomName`); **[Assumption: parameters from `conversation.md` from memory, check against the Talk 25 docs before M2]** |
| Add participants | `POST v4/room/{token}/participants` | `newParticipant`, `source` (`users`, `groups` …); for groups when creating **[Assumption, check as above]** |
| People search | `GET /ocs/v2.php/core/autocomplete/get` | Search for people and groups for "New chat" **[Unclear: parameters used by the Talk web frontend; check before M2]** |
| Message search | `GET /ocs/v2.php/search/providers/talk-message/search` | Nextcloud Unified Search, not in the Talk docs. Checked against Talk 25: `term`, `limit`, `cursor`; entries with `title`, `subline` (text) and `attributes.conversation`, `messageId`, `timestamp` (strings) |
| Shared media | `GET v1/chat/{token}/share/overview` | `rich-object-list-media` (optional) |
| File preview | `GET /index.php/core/preview?fileId=…&x=…&y=…&a=1` | Not documented in the Talk docs, checked against Talk 25: works with an app password for sender and recipient. File messages have the text `{file}` and a parameter of type `file` with `id`, `name`, `size`, `mimetype`, `etag`, `link`, `preview-available`, `width`, `height` (values as strings) |
| Notifications | `GET /ocs/v2.php/apps/notifications/api/v2/notifications` | `If-None-Match` with ETag → 304; 204 = throttle polling heavily; header `X-Nextcloud-User-Status: dnd` → do not show |
| Delete notification | `DELETE …/notifications/{id}` | When the room has been read |
| User status | `GET /ocs/v2.php/apps/user_status/api/v1/user_status`, `PUT …/user_status/status` | `statusType`: online/away/dnd/invisible/offline |
| Status of others | `GET …/user_status/api/v1/statuses` | Optional; `includeStatus` of the room list is usually enough |
| notify_push | WebSocket from `capabilities.notify_push.endpoints.websocket` | Events `notify_notification`, `notify_file`, `notify_activity` |
| HPB signaling | `GET /ocs/v2.php/apps/spreed/api/v3/signaling/settings` | Server, ticket, `helloAuthParams` (beta) |

### Minimum version

- Supported Nextcloud versions in December 2026:
  - 33: EOL 2027-02
  - 34: EOL 2027-06
  - 35: EOL 2027-09
- Talk N belongs to Nextcloud N+10.
- The target server runs Talk 25.0.8.
- **Decided:** Nextcloud 33 / Talk 23 as the lower bound, so that all supported Nextcloud versions work. Features are still strictly enabled and disabled per capability.
- Technical lower bound, if older servers are needed: Talk 19 / NC 29 (`edit-messages`, `delete-messages-unlimited`, `federation-v1`).
- Older servers lead to a clear notice "Server too old". The same applies to HTTP 426 from the server.

## 5. Local data model and cache

SQLite per account under `$XDG_DATA_HOME/talkfast/<account-id>/`, in WAL mode.

| Table | Key columns |
|---|---|
| `account` | id, server_url, login_name, user_id, display_name, capabilities_json, talk_hash, modified_before |
| `room` | token (PK), type, name, display_name, last_activity, unread_messages, unread_mention, last_read_message, last_common_read, notification_level, read_only, permissions, is_archived, is_favorite, status_json, last_message_id, updated_at |
| `message` | (room_token, id) PK, actor_type, actor_id, actor_display_name, timestamp, message, message_parameters_json, message_type, system_message, parent_id, reference_id, last_edit_timestamp, deleted, reactions_json, reactions_self_json |
| `room_window` | room_token, oldest_known_id, newest_known_id, has_more_older: contiguous ranges per room, to detect gaps |
| `outbox` | local_id, room_token, reference_id, message, reply_to, silent, state (pending/sending/failed), attempts, created_at |
| `notification_seen` | notification_id, room_token, shown_at: dedup |
| `attachment_cache` | file_id, etag, path, size, last_access: LRU, size limit |

- Indexes on `message(room_token, id DESC)` and `room(last_activity DESC)`.
- Local full-text search via FTS5 is optional in beta.

### Offline behavior

- The room list and already loaded messages are readable without a network. A banner shows "Offline, last synchronized …".
- Sending offline:
  - The message goes into the outbox and is shown as "sending".
  - After reconnecting it is sent, with the same `referenceId`.
  - When the `referenceId` appears in the long-poll, the outbox entry is replaced. This prevents duplicates.
- Read marker offline:
  - It is set locally and transmitted later.
  - Locally the highest value wins, because the server does not keep it monotonic (Wolkenfunk `read_high`).
- Editing, deleting and reactions are only possible online.

### Privacy

- Chat contents are stored in plain text on the server. Locally they are additionally stored in SQLite.
- **Decided:** SQLCipher with a random key in the Secret Service, as in ZapFast. If the key is missing, the app does not silently start with a new archive.
  - If the key is lost, the cache is discarded and reloaded from the server. This is possible without data loss, because the server is the source of truth. The app asks first.
- This costs startup time **[Assumption: small, measure in M0]**.
- Fallback, if SQLCipher misses the targets or cannot be packaged cleanly: unencrypted cache only after explicit consent in the settings.
- Logs contain no message texts, tokens or passwords.

## 6. UI concept

### Layout

- **Wide:** two columns.
  - On the left, the conversation list with avatar/initials, name, last message, time, unread badge and mention marker. Above it, search and filters (unread, favorites, archive).
  - On the right, the chat with header (name, status, menu), virtualized message history and input field (multi-line, reply preview, mention popup).
- **Narrow** (e.g. half the screen): one column with navigation "list → chat" (`AdwNavigationSplitView` or equivalent). No horizontal scrolling.
- **Messages:**
  - Consecutive messages from the same person are grouped.
  - Date separators, a "New messages" line from the read marker.
  - System messages muted.
  - Replies with the quoted parent; a click jumps there via the context API.
  - Reactions as chips.
- **Scroll behavior:**
  - Anchored to the bottom as long as you are at the bottom. When loading older messages, the position stays stable.
  - "Scroll to bottom" button with a counter of new messages.

### Keyboard shortcuts

**[Assumption]** Proposal, based on common chat clients.

| Shortcut | Action |
|---|---|
| `Ctrl+K` | Quick switcher for conversations |
| `Alt+↑/↓` | Previous/next conversation |
| `Alt+Shift+↑/↓` | Next unread |
| `Ctrl+F` | Search |
| `Enter` / `Shift+Enter` | Send / line break |
| `↑` in the empty input field | Edit last own message |
| `Ctrl+R` | Reply to focused message |
| `Esc` | Close reply/popup, otherwise focus to the list |
| `Ctrl+,` | Settings |
| `Ctrl+Q` | Quit |
| `Ctrl+W` | Close to the tray |
| `F6` | Switch between list, history and input |

- All shortcuts are listed in a help dialog (`Ctrl+?`).
- No shortcut without an alternative via menu or buttons.

### Themes

- Light and dark follow the system setting (`org.freedesktop.appearance.color-scheme` via the portal). A manual override is possible.
- High contrast is respected.
- System font size and text scaling are adopted. At 200 % zoom there is no loss of content.

### Accessibility (BITV 2.0 / WCAG 2.1 AA)

- Every action is reachable by keyboard.
  - Logical tab order, visible focus ring, no focus traps.
  - Dialogs set the focus when opening and restore it when closing.
- Accessible names:
  - Icon buttons have names.
  - Avatars are decorative.
  - The unread badge is announced as text ("3 unread, 1 mention").
- New messages in the open chat are announced via a live region or `gtk_accessible_announce()`, throttled. Focus and read marker do not jump.
- Message history as a list with items "name, time, text, reactions".
- **Deliberate limitation:**
  - For performance reasons, the message text is drawn by a custom widget, not by `GtkLabel` (measurements in `spikes/gtk-chat/README.md`).
  - The widget does not provide accessible text (`GtkAccessibleText`). Character- and word-wise reading within a message is therefore not possible with Orca.
  - Accessible alternative: each message is read as a whole via the accessible label of its row ("name, time: text").
  - The "Copy message" function (context menu and keyboard shortcut) must make the text available without selecting it.
  - The limitation is included in the accessibility statement.
- Messages outside the visible area must also be reachable. This is checked per toolkit in M0, acceptance criterion.
- Contrast:
  - Text 4.5:1, UI elements 3:1.
  - Status and unread never by color alone, but additionally by icon or text.
- Forms (login, settings): visible labels, errors at the field, understandable wording.
- Testing with Orca (GNOME and KDE), Accerciser and a contrast tool. Everything that cannot be fulfilled goes into an accessibility statement, together with an alternative.

### Language

- German and English from M1, via `gettext` (common in the GNOME ecosystem and on Flathub **[Assumption]**).
- The language follows the system language, fallback English.
- Date and number formats according to locale.

## 7. Performance targets and measurement

The hardware reference for all measurements is still to be defined, e.g. a mid-range laptop, **[Assumption]**.

| Target | Value | Measurement |
|---|---|---|
| Cold start to first frame with content from the cache | < 1 s (target < 500 ms) | Timestamp at process start → first frame with room list (log marker); `hyperfine` via a `--measure-startup` mode that exits after the first frame; 20 runs after `drop_caches` (cold) and without (warm) |
| Warm start (second invocation) | < 150 ms until window in foreground | Single-instance handover via D-Bus |
| Idle RAM after 5 min, 1 account, 200 rooms, 1 open chat | PSS < 100 MB (target < 60 MB) | `/proc/<pid>/smaps_rollup` (PSS, not RSS, because of graphics driver mappings); compare renderer variants (GSK GL/Vulkan/Cairo or wgpu/glow) |
| Idle CPU | ~0 % and no wakeups without an event | `pidstat -u 1`, `powertop`; long-poll waiting time must not produce frames |
| Scrolling | 60 fps or refresh rate, no frames > 16.7 ms with 50 000 messages | Synthetic chat (generator writes SQLite); automatic scrolling; frame times via GTK Inspector/Sysprof or `puffin` |
| Room switch | < 100 ms until content visible | Log timestamp command → rendered |
| Send (local echo) | < 50 ms | ditto |
| Binary/package size | recorded, no hard target | CI artifact |

- The values are **[Assumption]**: targets, not measurements.
- From M1, measurements run in CI as a regression test with tolerance, so that regressions are noticed.

### Measurement M1 (2026-12-15)

Device: laptop with Intel Core i5-1335U, 15 GB RAM, CPU governor `powersave`. App as release build in a virtual KWin (Wayland), local Nextcloud 35 with 215 rooms and one room with 5000 messages. Procedure in `README.md`, section "Measure performance".

| Target | Result (median) | Assessment |
|---|---|---|
| Start to room list from the cache < 1 s (target < 500 ms) | 348 ms (Vulkan), 311 ms (Cairo); first window after 252 / 209 ms | met |
| Idle PSS < 100 MB (target < 60 MB), 5 min, open room | 67.8 MB (Vulkan), 63.1 MB (Cairo) | limit met, target narrowly missed |
| Idle CPU ~0 % | 0.12 % (long-poll and notification polling) | met |
| Scrolling without jank | 30 s at 1000 px/s: p99 16.7 ms, 0.1–0.4 % frames above 1.5× median, no waiting at the top edge | met |
| Binary size | 10.7 MB | recorded |

Not measured: cold start after `drop_caches`, warm start via D-Bus, room switch, local echo when sending, scrolling with 50 000 messages.

## 8. Milestones

Effort estimates are deliberately omitted. They follow after M0, once toolkit and team are settled.

### M0 – Spike and toolkit decision

- A throwaway prototype in GTK4 with:
  - window
  - virtualized list with 50 000 messages of varying height and color emoji
  - input field
- Measure: cold start, PSS, idle CPU, scroll frame times.
- Check:
  - Orca reads list and messages and reaches items outside the visible area.
  - fcitx5/ibus with Compose.
  - 125 % fractional scaling on GNOME and KDE, Wayland and X11.
  - RTL text.
- Auth spike against the company server (test account):
  - Does the Login Flow v2 page redirect to the company IdP, and does it then return an app password?
  - Does an admin policy block app passwords (`auth_can_create_app_token`)?
  - Method B: Does Nextcloud accept the IdP token, and how many sessions are created during long-polling?
- HPB spike: connection with `hello` v2, `roomlist` events, chat events after room join; observe side effects on presence and notifications.
- Create the repository with `LICENSE` (GPL-3.0-or-later); check the licenses of dependencies for compatibility (e.g. with `cargo-deny`).
- Result: decision record (ADR) with measurements.

### M1 – MVP (read and send only, one account)

- Workspace, CI (fmt, clippy, tests), `talk-api` with the basic endpoints.
- Login Flow v2 (incl. SSO via the company IdP), manual app password, keyring, logout; interface `Credentials` already designed for bearer.
- Capabilities query, minimum version check.
- SQLite schema with SQLCipher, migrations, DB thread.
- i18n scaffolding with German and English.
- Room list with delta and full query, long-poll on the open chat, loading history.
- Sending with outbox and `referenceId`, replies (`replyTo`).
- Setting the read marker; unread counter.
- Desktop notifications via Notifications API polling with ETag.
- Cold start from the cache; offline banner.
- Basic accessibility (keyboard, names, focus); light/dark.
- Package: AppImage or tarball for internal tests.

### M2 – Beta

- ~~OAuth 2.0 / OIDC directly against the company IdP (method B)~~: deferred, see "Decisions".
- Mentions with autocomplete; basic Markdown formatting, links, mentions as chips.
- Reactions; editing and deleting own messages; mark as unread.
- Show file attachments: preview, open externally (portal OpenURI); clarification of preview and `messageParameters`.
- notify_push integration; polling remains as fallback. HPB WebSocket deferred (section 3, sync strategy).
- Tray with badge, single instance, autostart (portal Background).
- Set user status; show status in 1:1 rooms; notification level per room.
- New conversation: "New chat" dialog with people search; 1:1 and group (name, participants); an existing 1:1 chat is opened instead of created twice.
- Message search via the server's Unified Search (whole history instead of only the cache; local FTS5 search dropped for now), quick switcher `Ctrl+K`.
- Full accessibility check with Orca; contrast audit; live regions.
- Performance regression tests in CI.
- Build for internal tests (e.g. Flatpak bundle or tarball).

### M3 – Release 1.0

- Federation rooms (display, invitations), archive, threads read-only (per capability).
- Translations de/en complete; accessibility statement.
- Packaging: channels (Flathub, `.deb`, AUR, AppImage) are decided at this point; reproducible release builds, signed artifacts.
- Crash reports only local or opt-in; docs (README, user help, keyboard shortcuts).
- Optional: ARM64 build.

## 9. Risks and open questions

| Topic | Risk / open question | Handling |
|---|---|---|
| Long-poll timeout | Docs state max. 60 s, code limits to 30 s | Plan with 30 s, test behavior against the server |
| Server load and rate limits | No documented send rate limit; 429 from brute-force protection (e.g. many 404s on room tokens); polling by many clients loads the server | Long-poll only the open room; room list via delta; exponential backoff; on 429 respect `Retry-After` **[Unclear: whether the header is sent]**; no automatic retries on 404 for room tokens |
| Presence | Every request without `noStatusUpdate=1` sets the user online | `noStatusUpdate=1` everywhere; online status only on activity |
| Notification suppression | **[Unclear]** Whether the server suppresses notifications for rooms in which the client is "active" via join, and whether a join is needed for chat only | MVP without join; test against the server in M2 |
| HPB signaling | Delivers no message events without joining the room; joining suppresses notifications | Deferred; at most later for the open chat |
| notify_push | Not installed on every server; delivers no chat events; whether Talk sends `notify_custom` is **[Unclear]** | Use only as a trigger for fetches |
| Mobile push proxy | Only FCM/APNs, not usable for desktop | Do not use |
| Server versions | Fields and behavior change between Talk versions; NC 33 is EOL from 2027-02 | Capability switches; CI against NC 33/34/35; parse JSON tolerantly (ignore unknown fields, optional fields) |
| File attachments | Preview endpoint and `messageParameters` format for `file` not documented in the Talk docs; checked against Talk 25 (section 4), may change in future versions | Read fields tolerantly; without a preview, the "Open in Nextcloud" button remains |
| E2E encryption | Talk chat is not E2E-encrypted (spreed#1437 open); calls possibly are, not relevant | No client effort; encrypt the local cache (section 5) |
| Federation | 406/422 for federated rooms without a matching capability or with an unreachable remote server; details on `remoteServer` **[Unclear]** | Show errors understandably; federation features only in M3 |
| Toolkit maturity | GTK4: blurriness with fractional scaling (open bugs); RAM with GPU renderer | M0 spike with hard criteria; measure renderer variants; keep the core UI-independent |
| License | The project is under GPL-3.0-or-later. AGPL code (Wolkenfunk) is not taken over, because that would change the license of the whole to AGPL | Only reproduce behavior, write own code; check dependencies with `cargo-deny` |
| SSO via Login Flow v2 | That the Login Flow page follows the `user_oidc` redirect is plausible but not documented **[Unclear]**; admin policies can block app passwords; reports of logouts after ~10 min for desktop clients with `user_oidc` (issue #1152, open) | Auth spike in M0 against the company server |
| OIDC bearer | One session per request (`user_oidc` #1584); token expiry in the middle of a long-poll; the IdP must allow loopback redirects with any port and set `aud` correctly | Experimental behind a setting; refresh before expiry; on 401 renew once, then ask to log in again |
| Account lock in the IdP | App password (method A) may stay valid until Nextcloud revokes it | Clarify with the admin; possibly prefer method B once stable |
| Keyring | No Secret Service daemon active (e.g. minimal WMs) | Clear error message with instructions; no plain-text fallback without explicit consent |

## 10. Test strategy

- **Unit tests:**
  - Parsing of all response types against recorded JSON fixtures per Talk version.
  - Merge logic of the sync engine: deltas, gaps, outbox dedup via `referenceId`, monotonic read markers.
  - Backoff state machine.
- **Property tests (`proptest`):**
  - Any order of server events results in the same cache state.
  - Pagination results in no gaps and no duplicates.
- **HTTP mock tests (`wiremock`):**
  - 304, 412, 426, 429, 503 with maintenance header.
  - Abort in the middle of a long-poll, slow responses, Login Flow v2 incl. expiry after 20 min.
  - OIDC: mock IdP (discovery, token endpoint), PKCE, wrong `state`, expired access token with refresh, 401 without a valid refresh token.
- **Integration test with IdP:** Keycloak container as test IdP plus Nextcloud with `user_oidc` (SSO via Login Flow v2 and bearer validation) **[Assumption: Keycloak is sufficient as a neutral stand-in for the company IdP]**.
- **Integration tests in CI:**
  - Nextcloud containers 33, 34, 35 with the Talk app; test users via `occ`.
  - Real flows: login via app password, create room (via API in the test setup), send, receive, read, react.
  - Optionally notify_push in the container.
- **DB tests:** migrations from every earlier schema version; behavior with a corrupted database (clean rebuild from the server).
- **UI tests:**
  - Keep view models testable without a toolkit (plain Rust structs).
  - Smoke tests of the UI via AT-SPI (e.g. dogtail) **[Assumption: runnable in CI under Xvfb/headless Wayland]**. This makes them an accessibility test at the same time, checking whether all controls have a name.
- **Manual accessibility check before each milestone:**
  - Checklist according to WCAG 2.1 AA / BITV 2.0.
  - Orca on GNOME and KDE, keyboard only, 200 % zoom, high contrast, narrow window.
- **Performance tests:** as in section 7, automated with thresholds; synthetic database with 200 rooms and 50 000 messages.
- **Platform matrix (manual):**
  - GNOME and KDE, each Wayland and X11.
  - Flatpak and native package.
  - Fractional scaling 125/150 %, IME (fcitx5, ibus).

## Open items

1. **IdP product and bearer validation:** Not applicable as long as method B is deferred. Relevant only for method B. The Nextcloud admin must state which IdP it is and whether `check-bearer` can be enabled for the `user_oidc` provider. Method A (Login Flow v2 with SSO) does not need this.
2. **Distribution:** Decided once a state ready for publication is reached.
3. **Company-specific values** (server URL, IdP) do not belong in the public repository. A preset for company installations, if wanted, is provided via a separate configuration file.

## Appendix: Sources

**Talk API** (`nextcloud/spreed`, `docs/`; identical to nextcloud-talk.readthedocs.io):
- `chat.md`, `conversation.md`, `capabilities.md`, `participant.md`, `reaction.md`, `constants.md`, `signaling-messages.md`, `internal-signaling.md`, `global.md`, `settings.md`, `changelog.md`
- `lib/Controller/ChatController.php` (timeout limit)

**Nextcloud server and apps:**
- Login Flow v2: https://docs.nextcloud.com/server/latest/developer_manual/client_apis/LoginFlow/index.html
- User Status: https://docs.nextcloud.com/server/latest/developer_manual/client_apis/OCS/ocs-status-api.html
- Notifications: https://github.com/nextcloud/notifications/blob/master/docs/ocs-endpoint-v2.md, `push-v2.md`
- notify_push: https://github.com/nextcloud/notify_push (`DEVELOPING.md`)
- HPB: https://github.com/strukturag/nextcloud-spreed-signaling (`docs/standalone-signaling-api-v1.md`)
- Release schedule: https://github.com/nextcloud/server/wiki/Maintenance-and-Release-Schedule
- E2E chat: https://github.com/nextcloud/spreed/issues/1437

**Authentication with company IdP:**
- user_oidc: https://github.com/nextcloud/user_oidc (README, `CHANGELOG.md`, `SelfEncodedValidator.php`, `UpsertProvider.php`), issues #1584, #1672, #1255, #1152, PR #1221
- Nextcloud OAuth2 app: https://docs.nextcloud.com/server/latest/admin_manual/configuration_server/oauth2.html; PKCE PRs server#59930, #67563
- App token lifetime: https://docs.nextcloud.com/server/stable/admin_manual/configuration_user/authentication.html
- Sync client SSO via Login Flow: https://github.com/nextcloud/desktop/issues/1084
- RFC 8252 (OAuth for native apps): https://www.rfc-editor.org/rfc/rfc8252
- `openidconnect`: https://docs.rs/openidconnect/latest/openidconnect/

**Reference clients:**
- https://github.com/nextcloud/talk-desktop (issue #886, `notifications.store.js`)
- https://github.com/CarlSchwan/talk-desktop
- https://github.com/raph-ael/nextcloud-talk-legacy (`engine.rs`, `login.rs`)
- https://github.com/kalinbogatzevski/talq-desktop
- talk-android `OfflineFirstChatRepository.kt`
- https://github.com/crmne/zapfast (`Cargo.toml`, `AGENTS.md`)

**Toolkits:**
- egui `CHANGELOG.md` and releases (0.34–0.38), eframe `Cargo.toml`
- AccessKit: https://github.com/AccessKit/accesskit, `accesskit_unix`
- GTK blog 2024-03-08 and 2025-05-12
- GTK4 RAM: gtk4-rs #1732
- QTBUG-130116, KDE bug 452132
- iced #552
- `egui_virtual_list`, GTK `ListView.scroll_to`
- oo7, ksni, tray-icon
