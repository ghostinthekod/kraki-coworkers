import 'dart:convert';

import 'package:flutter_test/flutter_test.dart';
import 'package:foo_chat/api/mattermost_client.dart';

import 'fake_mattermost.dart';

void main() {
  final base = Uri.parse('https://mm.example.ts.net');

  group('login', () {
    test('posts login_id and password, keeps the Token header', () async {
      final fake = FakeMattermost({
        'POST /api/v4/users/login': (_) => jsonResponse(
            {'id': 'u1', 'username': 'lee.kowalski'},
            headers: {'token': 'sess-123'}),
      });
      final client = MattermostClient(baseUrl: base, httpClient: fake.client);

      final me = await client.login('lee.kowalski', 'Foo-User-2026!');

      final req = fake.last('POST', '/api/v4/users/login');
      expect(req.url.toString(), 'https://mm.example.ts.net/api/v4/users/login');
      expect(jsonDecode(req.body),
          {'login_id': 'lee.kowalski', 'password': 'Foo-User-2026!'});
      expect(req.headers['Content-Type'], startsWith('application/json'));
      expect(req.headers.containsKey('Authorization'), isFalse);
      expect(client.token, 'sess-123');
      expect(me.id, 'u1');
      expect(me.username, 'lee.kowalski');
    });

    test('surfaces Mattermost\'s error message', () async {
      final fake = FakeMattermost({
        'POST /api/v4/users/login': (_) => jsonResponse(
            {'message': 'Enter a valid email or username and/or password.'},
            status: 401),
      });
      final client = MattermostClient(baseUrl: base, httpClient: fake.client);

      await expectLater(
        client.login('lee', 'wrong'),
        throwsA(isA<ApiException>()
            .having((e) => e.statusCode, 'status', 401)
            .having((e) => e.message, 'message', contains('valid email'))),
      );
      expect(client.token, isNull);
    });

    test('fails without a Token header', () async {
      final fake = FakeMattermost({
        'POST /api/v4/users/login': (_) => jsonResponse({'id': 'u1'}),
      });
      final client = MattermostClient(baseUrl: base, httpClient: fake.client);
      await expectLater(client.login('a', 'b'), throwsA(isA<ApiException>()));
    });
  });

  test('authenticated calls send the bearer token', () async {
    final fake = FakeMattermost({
      'GET /api/v4/users/me': (_) => jsonResponse({'id': 'u1', 'username': 'lee'}),
    });
    final client =
        MattermostClient(baseUrl: base, httpClient: fake.client, token: 'sess-1');
    await client.me();
    expect(fake.last('GET', '/api/v4/users/me').headers['Authorization'],
        'Bearer sess-1');
  });

  test('refuses authenticated calls before sign-in', () async {
    final fake = FakeMattermost({});
    final client = MattermostClient(baseUrl: base, httpClient: fake.client);
    await expectLater(client.me(),
        throwsA(isA<ApiException>().having((e) => e.isUnauthorized, '401', true)));
    expect(fake.requests, isEmpty);
  });

  test('logout posts to /users/logout and forgets the token', () async {
    final fake = FakeMattermost({
      'POST /api/v4/users/logout': (_) => jsonResponse({'status': 'OK'}),
    });
    final client =
        MattermostClient(baseUrl: base, httpClient: fake.client, token: 't');
    await client.logout();
    expect(fake.last('POST', '/api/v4/users/logout').headers['Authorization'],
        'Bearer t');
    expect(client.token, isNull);
  });

  test('finds Kraki by username', () async {
    final fake = FakeMattermost({
      'GET /api/v4/users/username/kraki': (_) =>
          jsonResponse({'id': 'k1', 'username': 'kraki'}),
    });
    final client =
        MattermostClient(baseUrl: base, httpClient: fake.client, token: 't');
    final kraki = await client.userByUsername('kraki');
    expect(kraki.id, 'k1');
  });

  test('opens the DM with both user ids', () async {
    final fake = FakeMattermost({
      'POST /api/v4/channels/direct': (_) =>
          jsonResponse({'id': 'dm1', 'type': 'D'}, status: 201),
    });
    final client =
        MattermostClient(baseUrl: base, httpClient: fake.client, token: 't');
    final id = await client.directChannel('me', 'k1');
    expect(id, 'dm1');
    expect(jsonDecode(fake.last('POST', '/api/v4/channels/direct').body),
        ['me', 'k1']);
  });

  group('channel posts', () {
    late FakeMattermost fake;
    late MattermostClient client;

    setUp(() {
      fake = FakeMattermost({
        'GET /api/v4/channels/dm1/posts': (_) => jsonResponse(postList([
              postJson('p1', createAt: 1000),
              postJson('p2', rootId: 'p1', userId: 'k1', createAt: 2000,
                  reactions: []),
            ])),
      });
      client = MattermostClient(baseUrl: base, httpClient: fake.client, token: 't');
    });

    test('asks for a page', () async {
      final list = await client.channelPosts('dm1');
      final q = fake.last('GET', '/api/v4/channels/dm1/posts').url.queryParameters;
      expect(q, {'page': '0', 'per_page': '200'});
      expect(list.posts.keys, containsAll(['p1', 'p2']));
      expect(list.posts['p2']!.rootId, 'p1');
    });

    test('asks for changes since a time after a reconnect', () async {
      await client.channelPosts('dm1', since: 1700000000123);
      final q = fake.last('GET', '/api/v4/channels/dm1/posts').url.queryParameters;
      expect(q, {'since': '1700000000123'});
    });
  });

  test('reads a thread', () async {
    final fake = FakeMattermost({
      'GET /api/v4/posts/p1/thread': (_) => jsonResponse(postList([
            postJson('p1'),
            postJson('p2', rootId: 'p1', userId: 'k1', reactions: [
              reactionJson('k1', 'p2', 'white_check_mark'),
            ]),
          ])),
    });
    final client =
        MattermostClient(baseUrl: base, httpClient: fake.client, token: 't');
    final list = await client.thread('p1');
    expect(list.posts['p2']!.reactions.single.emojiName, 'white_check_mark');
  });

  group('createPost', () {
    late FakeMattermost fake;
    late MattermostClient client;

    setUp(() {
      fake = FakeMattermost({
        'POST /api/v4/posts': (r) {
          final body = jsonDecode(r.body) as Map<String, dynamic>;
          return jsonResponse(
              postJson('new', message: body['message'] as String,
                  rootId: body['root_id'] as String? ?? ''),
              status: 201);
        },
      });
      client = MattermostClient(baseUrl: base, httpClient: fake.client, token: 't');
    });

    test('a new chat has no root_id', () async {
      await client.createPost(channelId: 'dm1', message: 'Open PRs?');
      expect(jsonDecode(fake.last('POST', '/api/v4/posts').body),
          {'channel_id': 'dm1', 'message': 'Open PRs?'});
    });

    test('a follow-up carries the chat\'s root_id', () async {
      final post = await client.createPost(
          channelId: 'dm1', message: 'and closed ones?', rootId: 'p1');
      expect(jsonDecode(fake.last('POST', '/api/v4/posts').body), {
        'channel_id': 'dm1',
        'message': 'and closed ones?',
        'root_id': 'p1',
      });
      expect(post.rootId, 'p1');
    });
  });

  group('server URL', () {
    test('adds https and drops trailing slashes', () {
      expect(MattermostClient.parseServerUrl(' mm.example.ts.net/ ').toString(),
          'https://mm.example.ts.net');
    });

    test('keeps an explicit http scheme and port', () {
      expect(MattermostClient.parseServerUrl('http://localhost:8065').toString(),
          'http://localhost:8065');
    });

    test('rejects other schemes', () {
      expect(() => MattermostClient.parseServerUrl('ftp://x'),
          throwsFormatException);
    });

    test('maps to the WebSocket URL, keeping a sub-path', () {
      expect(
          MattermostClient(baseUrl: Uri.parse('https://h.ts.net/chat'))
              .websocketUrl
              .toString(),
          'wss://h.ts.net/chat/api/v4/websocket');
      expect(
          MattermostClient(baseUrl: Uri.parse('http://localhost:8065'))
              .websocketUrl
              .toString(),
          'ws://localhost:8065/api/v4/websocket');
    });
  });
}
