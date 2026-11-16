# Kraki mobile app

A small Flutter app for chatting with the coworker bot `@kraki`. It's a thin Mattermost client: it signs in as the employee and uses Mattermost's REST and WebSocket APIs. Mattermost stays the back end. Nothing in `crates/` or `docker-compose.yml` knows about the app; the run token service reads who asked from Mattermost's record of the post (ADR 0001), the same as for any other client.

## How it works

- **Sign in:** `POST /api/v4/users/login`. The session token from the `Token` response header is kept in secure storage (Keychain on iOS, Keystore on Android). Sign out calls `POST /api/v4/users/logout`.
- **Kraki's DM:** `GET /api/v4/users/username/kraki`, then `POST /api/v4/channels/direct` with both user ids.
- **A chat is a thread in that DM.** The chats list shows the DM's root posts. "New chat" posts without a `root_id`; follow-ups use the chat's first post as `root_id`. Kraki only remembers earlier turns within a thread (ADR 0011), so each chat is its own conversation.
- **Live updates** come over `/api/v4/websocket`, which is authenticated with an `authentication_challenge` frame:
  - a `posted` event from Kraki shows the answer;
  - Kraki's ⏳ reaction (`hourglass_flowing_sand`) on your post shows "Thinking…";
  - its ✅ (`white_check_mark`), or ⏳ being removed, ends it;
  - the connector's progress post in the thread (prop `coworker_progress`, P3.2-02) gives the step Kraki is on, "Looking for a runbook…", shown under the typing dots and in the chats list, never as a message. Edits change it; its deletion, once the answer is posted, removes it.

  After every (re)connect the app fetches `GET /api/v4/channels/{dm}/posts?since=<newest seen>` so nothing is missed.
- **Deleting a chat** is done by swiping it left, long-pressing it in the list, or with ⋮ → Delete chat. After a confirmation it calls `DELETE /api/v4/posts/{root}`, which deletes the whole thread in Mattermost.
- **Answers are Markdown** with sourcI e links, rendered with `flutter_markdown_plus`. Tapping a link opens it with `url_launcher`.

Push notifications, file uploads, the `/kraki` setup commands and Keycloak login are out of scope.

## Prerequisites

- Flutter SDK, stable channel (built and tested with Flutter 3.50 / Dart 3.14).
- The local stack running (`cargo xtask up` from the repo root), with the connector and worker up so Kraki answers.
- A seed account. Every employee has one, e.g. `lee.kowalski` / `Foo-User-2026!` (see the repo [README](../../README.md)).

The commands below go through `cargo xtask`, like the rest of the repo: they run in `solution/mobile/` whatever folder you start them from. `cargo xtask flutter <args>` runs any Flutter command there ([docs/xtask.md](../docs/xtask.md#mobile-app)).

```bash
cargo xtask flutter pub get
```

## Try it in a browser

This is the quickest loop: no emulator or phone needed. One command starts the dev proxy and the app:

```bash
cargo xtask mobile-web
```

Once Flutter says the app is being served, open **http://localhost:8098** and sign in. The Server field defaults to the page's own address, which is right.

`flutter run` serves the app on port 8099 (set in `web_dev_config.yaml`). The proxy on 8098 puts the app and Mattermost on one origin: `/api/...` goes to Mattermost on `localhost:8065`, everything else goes to the app. This is needed for three reasons:

- Without it, the browser would block cross-origin calls (CORS).
- Without it, the browser couldn't read the login response's `Token` header.
- Mattermost refuses browser WebSockets whose `Origin` isn't its site URL. The proxy opens the upstream socket itself, without an `Origin` header, the way the phone app does.

Flutter's own `web_dev_config.yaml` proxy can't handle the last one, because it doesn't forward WebSocket upgrades.

The proxy is for development only. Phones talk to Mattermost directly.

## Run it on a phone

### 1. Make Mattermost reachable from the phone

The compose file publishes Mattermost on `127.0.0.1:8065` only, so a phone can't reach it as is. The simplest way is [Tailscale](https://tailscale.com), with the laptop and the phone on the same tailnet:

```bash
tailscale serve --bg 8065
```

Mattermost is now at `https://<machine>.<tailnet>.ts.net`, with a valid certificate, from any device on your tailnet. `tailscale serve status` shows the address, and `tailscale serve --https=443 off` stops it.

### 2. Point Mattermost's site URL at that address

`MM_SERVICESETTINGS_SITEURL` must match the address the phone uses. It's `http://localhost:8065` in `docker-compose.yml`. Mattermost builds permalinks and other links from it, and checks request origins against it. Override it locally without editing the shared file, e.g. in a `docker-compose.override.yml` next to it:

```yaml
services:
  mattermost:
    environment:
      MM_SERVICESETTINGS_SITEURL: https://<machine>.<tailnet>.ts.net
```

Then recreate the container: `docker compose -p kraki up -d mattermost`. Set it back when you're done, or the web UI on `localhost:8065` will produce links to the tailnet address.

### 3. Build and run

```bash
cargo xtask flutter run --dart-define=FOO_MM_URL=https://<machine>.<tailnet>.ts.net
```

`FOO_MM_URL` only pre-fills the Server field on the login screen; you can change it there. The app remembers the last server you signed in to. The defaults are:

- web: the page's own origin;
- everything else: `http://localhost:8065`, which works on the iOS simulator.

On the Android emulator, `http://10.0.2.2:8065` reaches the host's Mattermost. Plain `http://` is allowed for development: the Android manifest sets `usesCleartextTraffic`, and iOS allows local networking.

The source links in Kraki's answers point at Gitea, BookStack and Redmine on `localhost`. They only open on the phone if you serve those over Tailscale too.

## Checks

```bash
cargo xtask flutter analyze
```

```bash
cargo xtask flutter test
```

The unit tests use a fake HTTP client (`package:http/testing.dart`). They cover:

- the REST client's requests: paths, query strings, JSON bodies, the `Authorization` header, and reading the `Token` header;
- grouping DM posts into chats and threads;
- the ⏳/✅ "thinking" state, and the step from progress posts;
- WebSocket event handling and catching up with `?since=` on reconnect;
- sign-in, sign-out and session restore.

## Layout

```
lib/
  main.dart                 app shell: login or chats, depending on AppState
  api/
    mattermost_client.dart  REST client (http)
    mattermost_socket.dart  WebSocket client with auth and reconnect (web_socket_channel)
    mm_types.dart           Mattermost wire types: user, post, reaction, event
    session_store.dart      token + server URL in flutter_secure_storage
  models/
    chat.dart               Chat: a thread in the DM; grouping posts into chats
    message.dart            Message: a post in a chat; the "thinking" rule
  state/
    app_state.dart          sign in / out / restore (ChangeNotifier)
    kraki_session.dart      the DM's posts, kept current from REST + WebSocket (ChangeNotifier)
  screens/                  login, chats list, chat
tool/web_dev_proxy.dart     dev-only same-origin proxy for the browser
test/
```

All packages are BSD-3-Clause: `http`, `web_socket_channel`, `flutter_secure_storage`, `flutter_markdown_plus`, `url_launcher`.

## Known limits

- The chats list is built from the newest 200 posts in the DM. Older chats drop off the list, though they stay in Mattermost.
- "Thinking…" relies on the connector's reactions. A post sent while the connector is down shows no indicator. Kraki answers it once the connector is back, and the app picks up the answer.
- Tested in a browser through the dev proxy against the local stack: sign-in, live Thinking…, Markdown answer, and a follow-up in the same thread. Not yet run on an Android or iOS device.
