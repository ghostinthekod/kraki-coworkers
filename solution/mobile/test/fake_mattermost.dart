import 'dart:convert';

import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

typedef Handler = http.Response Function(http.Request);

/// A fake Mattermost: records every request and answers from [routes],
/// keyed by `METHOD /path` (no query string).
class FakeMattermost {
  FakeMattermost(this.routes);

  final Map<String, Handler> routes;
  final List<http.Request> requests = [];

  late final http.Client client = MockClient((request) async {
    requests.add(request);
    final handler = routes['${request.method} ${request.url.path}'];
    if (handler == null) {
      return http.Response(
          jsonEncode({'message': 'no route', 'status_code': 404}), 404);
    }
    return handler(request);
  });

  http.Request last(String method, String path) => requests
      .lastWhere((r) => r.method == method && r.url.path == path);
}

http.Response jsonResponse(Object body,
        {int status = 200, Map<String, String> headers = const {}}) =>
    http.Response(jsonEncode(body), status,
        headers: {'content-type': 'application/json', ...headers});

Map<String, dynamic> postJson(
  String id, {
  String userId = 'me',
  String rootId = '',
  String message = 'hi',
  int createAt = 1000,
  String channelId = 'dm',
  String type = '',
  List<Map<String, String>> reactions = const [],
  Map<String, dynamic> props = const {},
  int deleteAt = 0,
}) =>
    {
      'id': id,
      'channel_id': channelId,
      'user_id': userId,
      'root_id': rootId,
      'message': message,
      'type': type,
      'create_at': createAt,
      'update_at': createAt,
      'delete_at': deleteAt,
      if (props.isNotEmpty) 'props': props,
      if (reactions.isNotEmpty) 'metadata': {'reactions': reactions},
    };

Map<String, dynamic> postList(List<Map<String, dynamic>> posts) => {
      'order': [for (final p in posts.reversed) p['id']],
      'posts': {for (final p in posts) p['id'] as String: p},
    };

Map<String, String> reactionJson(String userId, String postId, String emoji) =>
    {'user_id': userId, 'post_id': postId, 'emoji_name': emoji};
