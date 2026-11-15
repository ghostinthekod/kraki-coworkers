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

  test('deleting a chat deletes its root post and drops the thread', () async {
    fake.routes['DELETE /api/v4/posts/a'] = (_) => jsonResponse({'status': 'OK'});
    final s = session();
    await s.start();
    await s.deleteChat('a');
    final req = fake.last('DELETE', '/api/v4/posts/a');
    expect(req.headers['Authorization'], 'Bearer t');
    expect(s.chats, isEmpty);
    expect(s.thread('a'), isEmpty);
  });

  test('a failed delete keeps the chat', () async {
    fake.routes['DELETE /api/v4/posts/a'] =
        (_) => jsonResponse({'message': 'no permission'}, status: 403);
    final s = session();
    await s.start();
    await expectLater(s.deleteChat('a'), throwsA(isA<ApiException>()));
    expect(s.chats.single.rootId, 'a');
  });

  test('a root deleted elsewhere takes its replies with it', () async {
    final s = session();
    await s.start();
    s.applyEvent(event('post_deleted', 'post', postJson('a')));
    expect(s.chats, isEmpty);
    expect(s.thread('a'), isEmpty);
  });

  group('interactive buttons', () {
    // The draft-ticket post as Mattermost serves it to a client (no integration URL).
    final draft = {
      ...postJson('d', rootId: 'a', userId: kraki, createAt: 3000,
          message: '**Draft ticket** for Engineering\n**testing kraki**'),
      'props': {
        'from_bot': 'true',
        'attachments': [
          {
            'id': 0, 'text': '', 'fields': null,
            'actions': [
              {'id': 'approve', 'name': 'Approve', 'style': 'primary'},
              {'id': 'reject', 'name': 'Reject', 'style': 'danger'},
            ],
          },
        ],
      },
    };

    test('the draft ticket\'s buttons reach the message', () async {
      final s = session();
      await s.start();
      s.applyEvent(event('posted', 'post', draft));
      final m = s.thread('a').last;
      expect(m.fromKraki, isTrue);
      expect(m.attachments.single.actions.map((a) => (a.id, a.name, a.style)),
          [('approve', 'Approve', 'primary'), ('reject', 'Reject', 'danger')]);
    });

    test('a click posts the action and reloads the thread', () async {
      fake.routes['POST /api/v4/posts/d/actions/approve'] =
          (_) => jsonResponse({'status': 'OK'});
      fake.routes['GET /api/v4/posts/a/thread'] = (_) => jsonResponse(postList([
            postJson('a', message: 'open PRs?', createAt: 1000),
            postJson('d', rootId: 'a', userId: kraki, createAt: 3000,
                message: 'Approved by @lee.kowalski: filed #812'),
          ]));
      final s = session();
      await s.start();
      s.applyEvent(event('posted', 'post', draft));
      await s.clickAction('d', 'approve');

      final req = fake.last('POST', '/api/v4/posts/d/actions/approve');
      expect(req.headers['Authorization'], 'Bearer t');
      expect(jsonDecode(req.body), <String, dynamic>{});
      final m = s.thread('a').last;
      expect(m.text, 'Approved by @lee.kowalski: filed #812');
      expect(m.attachments, isEmpty);
    });

    test('a refused click surfaces the error', () async {
      fake.routes['POST /api/v4/posts/d/actions/approve'] = (_) =>
          jsonResponse({'message': 'only the asker can approve'}, status: 403);
      final s = session();
      await s.start();
      s.applyEvent(event('posted', 'post', draft));
      await expectLater(s.clickAction('d', 'approve'),
          throwsA(isA<ApiException>().having((e) => e.message, 'message', contains('asker'))));
    });
  });

  test('progress posts drive the step: created, edited, then gone with the answer', () async {
    final s = session();
    await s.start();
    Map<String, dynamic> progress(String text) => postJson('prog',
        rootId: 'a',
        userId: kraki,
        message: text,
        createAt: 3000,
        props: {kProgressProp: 'a:eng-api-gateway'});

    expect(s.step('a'), isNull);
    s.applyEvent(event('posted', 'post', progress('⏳ Looking up the owner…')));
    expect(s.step('a'), 'Looking up the owner');
    expect(s.chats.single.step, 'Looking up the owner');
    expect(s.thread('a').map((m) => m.id), ['a', 'a1'], reason: 'not a message');

    s.applyEvent(event('post_edited', 'post', progress('⏳ Writing the answer…')));
    expect(s.step('a'), 'Writing the answer');

    // The connector posts the answer, then deletes the progress post.
    s.applyEvent(event('posted', 'post',
        postJson('ans', rootId: 'a', userId: kraki, message: 'team-eng-billing', createAt: 5000)));
    s.applyEvent(event('post_deleted', 'post', progress('⏳ Writing the answer…')));
    expect(s.step('a'), isNull);
    expect(s.chats.single.step, isNull);
    expect(s.chats.single.preview, 'team-eng-billing');
    expect(s.thread('a').last.id, 'ans');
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
