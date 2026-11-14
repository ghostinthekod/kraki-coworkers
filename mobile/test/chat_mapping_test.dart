import 'package:flutter_test/flutter_test.dart';
import 'package:foo_chat/api/mm_types.dart';
import 'package:foo_chat/models/chat.dart';
import 'package:foo_chat/models/message.dart';

import 'fake_mattermost.dart';

MmPost post(
  String id, {
  String userId = 'me',
  String rootId = '',
  String message = 'hi',
  int createAt = 1000,
  String type = '',
  List<Map<String, String>> reactions = const [],
}) =>
    MmPost.fromJson(postJson(id,
        userId: userId,
        rootId: rootId,
        message: message,
        createAt: createAt,
        type: type,
        reactions: reactions));

void main() {
  const kraki = 'k1';

  group('Chat.listFrom', () {
    test('each root post is a chat, newest activity first', () {
      final chats = Chat.listFrom([
        post('a', message: 'Open PRs on api-gateway?', createAt: 1000),
        post('a1', rootId: 'a', userId: kraki, message: 'There are 3.', createAt: 5000),
        post('b', message: 'Who owns payroll?', createAt: 3000),
      ], krakiId: kraki);

      expect(chats.map((c) => c.rootId), ['a', 'b']);
      expect(chats[0].title, 'Open PRs on api-gateway?');
      expect(chats[0].preview, 'There are 3.');
      expect(chats[0].lastFromKraki, isTrue);
      expect(chats[0].lastActivity.millisecondsSinceEpoch, 5000);
      expect(chats[1].lastFromKraki, isFalse);
    });

    test('leaves out system posts and orphan replies', () {
      final chats = Chat.listFrom([
        post('s', type: 'system_join_channel', message: 'joined'),
        post('r', rootId: 'gone', message: 'reply to an old chat'),
        post('a', message: 'hello'),
      ], krakiId: kraki);
      expect(chats.map((c) => c.rootId), ['a']);
    });

    test('a chat is thinking while Kraki\'s hourglass is on a post', () {
      final chats = Chat.listFrom([
        post('a', message: 'q1'),
        post('a1', rootId: 'a', userId: kraki, createAt: 2000),
        post('a2', rootId: 'a', message: 'follow-up', createAt: 3000,
            reactions: [reactionJson(kraki, 'a2', kThinkingEmoji)]),
      ], krakiId: kraki);
      expect(chats.single.thinking, isTrue);
    });

    test('title drops a leading @kraki and keeps the first line', () {
      expect(Chat.titleFor('@kraki: what changed\nin the gateway?'), 'what changed');
      expect(Chat.titleFor('\n\n  hello  '), 'hello');
      expect(Chat.titleFor(''), 'New chat');
      final long = 'x' * 200;
      expect(Chat.titleFor(long).length, Chat.maxTitleLength);
      expect(Chat.titleFor(long), endsWith('…'));
    });
  });

  group('Message.threadFrom', () {
    final posts = [
      post('b', message: 'other chat', createAt: 500),
      post('a2', rootId: 'a', message: 'and closed?', createAt: 3000),
      post('a', message: 'open PRs?', createAt: 1000),
      post('a1', rootId: 'a', userId: kraki, message: '**3** open', createAt: 2000),
    ];

    test('the root and its replies, oldest first', () {
      final thread = Message.threadFrom(posts, 'a', krakiId: kraki);
      expect(thread.map((m) => m.id), ['a', 'a1', 'a2']);
      expect(thread.map((m) => m.fromKraki), [false, true, false]);
      expect(thread[1].text, '**3** open');
    });

    test('does not mix in other chats', () {
      expect(Message.threadFrom(posts, 'b', krakiId: kraki).map((m) => m.id), ['b']);
    });
  });

  group('thinking', () {
    test('hourglass from Kraki means thinking', () {
      final p = post('a', reactions: [reactionJson(kraki, 'a', kThinkingEmoji)]);
      expect(isKrakiThinkingOn(p, kraki), isTrue);
    });

    test('a check mark from Kraki ends it', () {
      final p = post('a', reactions: [
        reactionJson(kraki, 'a', kThinkingEmoji),
        reactionJson(kraki, 'a', kDoneEmoji),
      ]);
      expect(isKrakiThinkingOn(p, kraki), isFalse);
    });

    test('someone else\'s hourglass does not count', () {
      final p = post('a', reactions: [reactionJson('me', 'a', kThinkingEmoji)]);
      expect(isKrakiThinkingOn(p, kraki), isFalse);
    });
  });

  group('MmEvent', () {
    test('parses a posted event with the post as a JSON string', () {
      final e = MmEvent.tryParse(
          '{"event":"posted","data":{"post":"{\\"id\\":\\"p\\",\\"channel_id\\":\\"dm\\",\\"user_id\\":\\"k1\\",\\"root_id\\":\\"r\\",\\"message\\":\\"hi\\"}"},"broadcast":{"channel_id":"dm"},"seq":3}')!;
      expect(e.event, 'posted');
      expect(e.channelId, 'dm');
      expect(e.post!.rootId, 'r');
    });

    test('ignores replies to our own requests', () {
      expect(MmEvent.tryParse('{"status":"OK","seq_reply":1}'), isNull);
      expect(MmEvent.tryParse('not json'), isNull);
    });
  });
}
