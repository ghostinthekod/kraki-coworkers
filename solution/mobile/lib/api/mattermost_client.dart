// REST client for the handful of Mattermost API v4 endpoints the app needs.
//
// The app signs in as the employee, so every call runs with their session
// and their permissions. The back end decides who asked from Mattermost's own
// record of the post (ADR 0001), so nothing here is trusted by the platform.

import 'dart:convert';

import 'package:http/http.dart' as http;

import 'mm_types.dart';

class ApiException implements Exception {
  const ApiException(this.statusCode, this.message);

  final int statusCode;
  final String message;

  bool get isUnauthorized => statusCode == 401;

  @override
  String toString() => 'ApiException($statusCode): $message';
}

class MattermostClient {
  MattermostClient({required this.baseUrl, this.token, http.Client? httpClient})
      : _http = httpClient ?? http.Client();

  /// The Mattermost site URL, e.g. `https://foo-laptop.tailnet.ts.net`.
  final Uri baseUrl;

  /// The session token. Set by [login], cleared by [logout].
  String? token;

  final http.Client _http;

  /// Turns what the person typed into a site URL: trims it, adds `https://`
  /// when no scheme is given and drops a trailing slash.
  static Uri parseServerUrl(String input) {
    var text = input.trim();
    if (!text.contains('://')) text = 'https://$text';
    while (text.endsWith('/')) {
      text = text.substring(0, text.length - 1);
    }
    final uri = Uri.parse(text);
    if (!uri.hasAuthority || (uri.scheme != 'http' && uri.scheme != 'https')) {
      throw const FormatException('Enter an http:// or https:// address');
    }
    return uri;
  }

  /// `POST /api/v4/users/login`. The session token comes back in the
  /// `Token` response header, the signed-in user in the body.
  Future<MmUser> login(String loginId, String password) async {
    final response = await _send('POST', '/users/login',
        body: {'login_id': loginId, 'password': password}, auth: false);
    final sessionToken = response.headers['token'];
    if (sessionToken == null || sessionToken.isEmpty) {
      throw const ApiException(500, 'Mattermost sent no session token');
    }
    token = sessionToken;
    return MmUser.fromJson(_json(response));
  }

  /// `POST /api/v4/users/logout`. Ends the session on the server.
  Future<void> logout() async {
    try {
      await _send('POST', '/users/logout');
    } finally {
      token = null;
    }
  }

  /// `GET /api/v4/users/me`.
  Future<MmUser> me() async => MmUser.fromJson(_json(await _send('GET', '/users/me')));

  /// `GET /api/v4/users/username/{username}`.
  Future<MmUser> userByUsername(String username) async => MmUser.fromJson(
      _json(await _send('GET', '/users/username/${Uri.encodeComponent(username)}')));

  /// `POST /api/v4/channels/direct` with both user ids. Returns the DM
  /// channel id; Mattermost returns the existing channel if there is one.
  Future<String> directChannel(String myId, String otherId) async {
    final response =
        await _send('POST', '/channels/direct', body: [myId, otherId]);
    return _json(response)['id'] as String;
  }

  /// `GET /api/v4/channels/{id}/posts`. With [since] (ms since the epoch)
  /// returns every post created, edited or deleted since then; otherwise
  /// one page of the newest posts.
  Future<MmPostList> channelPosts(
    String channelId, {
    int? since,
    int page = 0,
    int perPage = 200,
  }) async {
    final query = since != null
        ? {'since': '$since'}
        : {'page': '$page', 'per_page': '$perPage'};
    final response =
        await _send('GET', '/channels/$channelId/posts', query: query);
    return MmPostList.fromJson(_json(response));
  }

  /// `GET /api/v4/posts/{rootId}/thread`: the root post and all replies.
  Future<MmPostList> thread(String rootId) async =>
      MmPostList.fromJson(_json(await _send('GET', '/posts/$rootId/thread')));

  /// `POST /api/v4/posts`. Without [rootId] the post starts a new thread.
  Future<MmPost> createPost({
    required String channelId,
    required String message,
    String? rootId,
  }) async {
    final response = await _send('POST', '/posts', body: {
      'channel_id': channelId,
      'message': message,
      if (rootId != null && rootId.isNotEmpty) 'root_id': rootId,
    });
    return MmPost.fromJson(_json(response));
  }

  /// `DELETE /api/v4/posts/{id}`. Deleting a thread's root post deletes the
  /// whole thread in Mattermost, replies included.
  Future<void> deletePost(String postId) async {
    await _send('DELETE', '/posts/$postId');
  }

  /// `POST /api/v4/posts/{postId}/actions/{actionId}`: a button click on an
  /// interactive message. Mattermost calls the integration as the signed-in
  /// user, so the integration decides who may approve, not the app.
  Future<void> doPostAction(String postId, String actionId) async {
    await _send('POST', '/posts/$postId/actions/$actionId', body: const {});
  }

  /// `ws(s)://<site>/api/v4/websocket`.
  Uri get websocketUrl => baseUrl.replace(
        scheme: baseUrl.scheme == 'https' ? 'wss' : 'ws',
        path: '${baseUrl.path}/api/v4/websocket',
      );

  void close() => _http.close();

  Future<http.Response> _send(
    String method,
    String path, {
    Object? body,
    Map<String, String>? query,
    bool auth = true,
  }) async {
    final uri = baseUrl.replace(
      path: '${baseUrl.path}/api/v4$path',
      queryParameters: query,
    );
    final request = http.Request(method, uri)
      ..headers['Accept'] = 'application/json'
      // Mattermost answers 401s without a WWW-Authenticate challenge for XHRs.
      ..headers['X-Requested-With'] = 'XMLHttpRequest';
    if (auth) {
      final t = token;
      if (t == null) throw const ApiException(401, 'Not signed in');
      request.headers['Authorization'] = 'Bearer $t';
    }
    if (body != null) {
      request.headers['Content-Type'] = 'application/json';
      request.body = jsonEncode(body);
    }
    final response = await http.Response.fromStream(await _http.send(request));
    if (response.statusCode < 200 || response.statusCode >= 300) {
      throw ApiException(response.statusCode, _errorMessage(response));
    }
    return response;
  }

  static Map<String, dynamic> _json(http.Response response) {
    final decoded = jsonDecode(utf8.decode(response.bodyBytes));
    if (decoded is! Map<String, dynamic>) {
      throw ApiException(response.statusCode, 'Unexpected response');
    }
    return decoded;
  }

  static String _errorMessage(http.Response response) {
    try {
      final decoded = jsonDecode(utf8.decode(response.bodyBytes));
      if (decoded is Map<String, dynamic> && decoded['message'] is String) {
        return decoded['message'] as String;
      }
    } on FormatException {
      // fall through
    }
    return 'HTTP ${response.statusCode}';
  }
}
