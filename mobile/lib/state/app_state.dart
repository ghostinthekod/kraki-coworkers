// Sign-in state: restore a saved session, sign in, sign out.

import 'package:flutter/foundation.dart';
import 'package:http/http.dart' as http;

import '../api/mattermost_client.dart';
import '../api/mattermost_socket.dart';
import '../api/session_store.dart';
import 'kraki_session.dart';

/// Set at build time: `--dart-define=FOO_MM_URL=https://host.tailnet.ts.net`.
const String _definedServerUrl = String.fromEnvironment('FOO_MM_URL');

/// The coworker bot's Mattermost username.
const String kKrakiUsername = 'kraki';

/// The server address shown on the login screen the first time. On the web
/// it defaults to the page's own origin, so a same-origin proxy just works.
String defaultServerUrl() {
  if (_definedServerUrl.isNotEmpty) return _definedServerUrl;
  if (kIsWeb) return Uri.base.origin;
  return 'http://localhost:8065';
}

enum AuthStatus { starting, signedOut, signedIn }

class AppState extends ChangeNotifier {
  AppState({
    required this.store,
    http.Client Function()? httpClientFactory,
    this.connectSocket = true,
  }) : _httpClientFactory = httpClientFactory ?? http.Client.new;

  final SessionStore store;
  final http.Client Function() _httpClientFactory;

  /// Off in tests, where there is no server to open a WebSocket to.
  final bool connectSocket;

  AuthStatus status = AuthStatus.starting;
  String serverUrl = defaultServerUrl();
  String? error;
  KrakiSession? session;

  /// Picks up a saved session, if there is one and it still works.
  Future<void> restore() async {
    serverUrl = await store.readServerUrl() ?? serverUrl;
    final token = await store.readToken();
    if (token == null) return _set(AuthStatus.signedOut);
    final client = _client(serverUrl)..token = token;
    try {
      await _open(client);
    } on ApiException catch (e) {
      if (e.isUnauthorized) await store.deleteToken();
      error = e.isUnauthorized ? null : e.message;
      client.close();
      _set(AuthStatus.signedOut);
    } catch (_) {
      error = 'Can\'t reach $serverUrl';
      client.close();
      _set(AuthStatus.signedOut);
    }
  }

  /// Signs in with Mattermost username (or email) and password.
  Future<void> signIn(String server, String loginId, String password) async {
    error = null;
    final Uri base;
    try {
      base = MattermostClient.parseServerUrl(server);
    } on FormatException catch (e) {
      error = e.message;
      return _set(AuthStatus.signedOut);
    }
    serverUrl = base.toString();
    final client = _client(serverUrl);
    try {
      await client.login(loginId.trim(), password);
      await store.writeServerUrl(serverUrl);
      await store.writeToken(client.token!);
      await _open(client);
    } on ApiException catch (e) {
      error = e.message;
      client.close();
      _set(AuthStatus.signedOut);
    } catch (_) {
      error = 'Can\'t reach $serverUrl';
      client.close();
      _set(AuthStatus.signedOut);
    }
  }

  Future<void> signOut() async {
    final current = session;
    session = null;
    _set(AuthStatus.signedOut);
    current?.dispose();
    try {
      await current?.client.logout();
    } catch (_) {
      // The token is dropped locally either way.
    }
    current?.client.close();
    await store.deleteToken();
  }

  MattermostClient _client(String url) => MattermostClient(
      baseUrl: MattermostClient.parseServerUrl(url),
      httpClient: _httpClientFactory());

  Future<void> _open(MattermostClient client) async {
    final me = await client.me();
    final kraki = await client.userByUsername(kKrakiUsername);
    final channelId = await client.directChannel(me.id, kraki.id);
    final next = KrakiSession(
      client: client,
      me: me,
      kraki: kraki,
      channelId: channelId,
      socketFactory: connectSocket
          ? () => MattermostSocket(url: client.websocketUrl, token: client.token!)
          : null,
    );
    await next.start();
    session = next;
    _set(AuthStatus.signedIn);
  }

  void _set(AuthStatus next) {
    status = next;
    notifyListeners();
  }
}
