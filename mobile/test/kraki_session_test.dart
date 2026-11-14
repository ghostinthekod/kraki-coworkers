import 'dart:convert';

import 'package:flutter_test/flutter_test.dart';
import 'package:foo_chat/api/mattermost_client.dart';
import 'package:foo_chat/api/mattermost_socket.dart';
import 'package:foo_chat/api/mm_types.dart';
import 'package:foo_chat/api/session_store.dart';
import 'package:foo_chat/state/app_state.dart';
import 'package:foo_chat/state/kraki_session.dart';

import 'fake_mattermost.dart';

const kraki = 'k1';

MmEvent event(String name, String key, Map<String, dynamic> payload) => MmEvent(
      event: name,
      data: {key: jsonEncode(payload)},
      broadcast: const {'channel_id': 'dm'},
    );

void main() {
  late FakeMattermost fake;
  late List<Map<String, dynamic>> sinceAnswer;

  setUp(() {
    sinceAnswer = [];
    fake = FakeMattermost({
      'GET /api/v4/channels/dm/posts': (r) => jsonResponse(postList(
          r.url.queryParameters.containsKey('since')
              ? sinceAnswer
              : [
                  postJson('a', message: 'open PRs?', createAt: 1000),
                  postJson('a1', rootId: 'a', userId: kraki, message: '3', createAt: 2000),
                ])),
      'POST /api/v4/posts': (r) {
        final body = jsonDecode(r.body) as Map<String, dynamic>;
        return jsonResponse(
            postJson(body['root_id'] == null ? 'new' : 'follow',
                message: body['message'] as String,
                rootId: body['root_id'] as String? ?? '',
                createAt: 4000),
            status: 201);
      },
    });
  });

  KrakiSession session() => KrakiSession(
        client: MattermostClient(
            baseUrl: Uri.parse('http://mm'), httpClient: fake.client, token: 't'),
        me: const MmUser(id: 'me', username: 'lee.kowalski'),
        kraki: const MmUser(id: kraki, username: 'kraki'),
        channelId: 'dm',
      );

  test('loads the DM into chats', () async {
    final s = session();
    await s.start();
    expect(s.chats.single.rootId, 'a');
    expect(s.thread('a').map((m) => m.id), ['a', 'a1']);
  });

  test('a new chat posts without root_id, a follow-up with it', () async {
    final s = session();
    await s.start();
    final root = await s.send('Who owns payroll?');
    expect(root.isRoot, isTrue);
    await s.send('and their manager?', rootId: 'a');
    final bodies = fake.requests
        .where((r) => r.method == 'POST')
        .map((r) => jsonDecode(r.body))
        .toList();
    expect(bodies[0], isNot(contains('root_id')));
    expect(bodies[1]['root_id'], 'a');
    expect(s.chats.map((c) => c.rootId), contains('new'));
  });

  test('reactions drive Thinking…, Kraki\'s post shows the answer', () async {
    final s = session();
    await s.start();
    await s.send('and closed ones?', rootId: 'a');

    s.applyEvent(event('reaction_added', 'reaction',
        reactionJson(kraki, 'follow', kThinkingEmoji)));
    expect(s.thread('a').last.thinking, isTrue);
    expect(s.chats.single.thinking, isTrue);

    // The answer arrives, then the connector swaps ⏳ for ✅.
    s.applyEvent(event('posted', 'post',
        postJson('ans', rootId: 'a', userId: kraki, message: '**5** closed', createAt: 5000)));
    s.applyEvent(event('reaction_removed', 'reaction',
        reactionJson(kraki, 'follow', kThinkingEmoji)));
    s.applyEvent(event('reaction_added', 'reaction',
        reactionJson(kraki, 'follow', kDoneEmoji)));

    final thread = s.thread('a');
    expect(thread.map((m) => m.id), ['a', 'a1', 'follow', 'ans']);
    expect(thread.any((m) => m.thinking), isFalse);
    expect(thread.last.fromKraki, isTrue);
  });

  test('a posted event keeps the reactions already seen', () async {
    final s = session();
    await s.start();
    s.applyEvent(event('reaction_added', 'reaction',
        reactionJson(kraki, 'a', kThinkingEmoji)));
    s.applyEvent(event('post_edited', 'post', postJson('a', message: 'open PRs? (edited)')));
    expect(s.thread('a').first.thinking, isTrue);
    expect(s.thread('a').first.text, 'open PRs? (edited)');
  });

  test('ignores posts from other channels', () async {
    final s = session();
    await s.start();
    s.applyEvent(event('posted', 'post', postJson('x', channelId: 'town-square')));
    expect(s.chats.map((c) => c.rootId), ['a']);
  });

  test('hello catches up with ?since= the newest post seen', () async {
    final s = session();
    await s.start();
    sinceAnswer = [
      postJson('late', rootId: 'a', userId: kraki, message: 'missed', createAt: 3000),
    ];
    s.applyEvent(const MmEvent(event: 'hello'));
    await pumpEventQueue();
    final since = fake.requests.last.url.queryParameters['since'];
    expect(since, '2000');
    expect(s.thread('a').last.text, 'missed');
  });

  test('deleted posts drop out', () async {
    final s = session();
    await s.start();
    s.applyEvent(event('post_deleted', 'post', postJson('a1', rootId: 'a')));
    expect(s.thread('a').map((m) => m.id), ['a']);
  });

  group('socket helpers', () {
    test('authentication challenge shape', () {
      expect(jsonDecode(authenticationChallenge('tok', 1)), {
        'seq': 1,
        'action': 'authentication_challenge',
        'data': {'token': 'tok'},
      });
    });

    test('backoff doubles and caps at 30 s', () {
      expect(reconnectDelay(0), const Duration(seconds: 1));
      expect(reconnectDelay(3), const Duration(seconds: 8));
      expect(reconnectDelay(20), const Duration(seconds: 30));
    });
  });

  group('AppState', () {
    Map<String, Handler> signInRoutes() => {
          'POST /api/v4/users/login': (_) =>
              jsonResponse({'id': 'me', 'username': 'lee'}, headers: {'token': 'sess'}),
          'GET /api/v4/users/me': (_) => jsonResponse({'id': 'me', 'username': 'lee'}),
          'GET /api/v4/users/username/kraki': (_) =>
              jsonResponse({'id': kraki, 'username': 'kraki'}),
          'POST /api/v4/channels/direct': (_) => jsonResponse({'id': 'dm'}, status: 201),
          'GET /api/v4/channels/dm/posts': (_) => jsonResponse(postList([])),
          'POST /api/v4/users/logout': (_) => jsonResponse({'status': 'OK'}),
        };

    test('sign in stores the token and opens the DM; sign out clears it', () async {
      final fake = FakeMattermost(signInRoutes());
      final store = MemorySessionStore();
      final app = AppState(
          store: store, httpClientFactory: () => fake.client, connectSocket: false);

      await app.signIn('http://localhost:8065', 'lee.kowalski', 'pw');
      expect(app.status, AuthStatus.signedIn);
      expect(store.token, 'sess');
      expect(store.serverUrl, 'http://localhost:8065');
      expect(app.session!.channelId, 'dm');

      await app.signOut();
      expect(app.status, AuthStatus.signedOut);
      expect(store.token, isNull);
      expect(fake.requests.map((r) => r.url.path), contains('/api/v4/users/logout'));
    });

    test('a saved token that no longer works sends you to sign in', () async {
      final fake = FakeMattermost({
        'GET /api/v4/users/me': (_) =>
            jsonResponse({'message': 'Invalid or expired session'}, status: 401),
      });
      final store = MemorySessionStore()
        ..serverUrl = 'http://localhost:8065'
        ..token = 'old';
      final app = AppState(
          store: store, httpClientFactory: () => fake.client, connectSocket: false);
      await app.restore();
      expect(app.status, AuthStatus.signedOut);
      expect(store.token, isNull);
    });
  });
}
