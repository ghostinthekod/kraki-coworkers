import '../api/mm_types.dart';
import 'message.dart';

/// One conversation with Kraki: a thread in the person's DM with the bot.
///
/// Kraki only remembers earlier turns within a thread (ADR 0011), so each
/// thread is its own chat. Its id is the root post's id; follow-ups are
/// posted with that id as `root_id`.
class Chat {
  const Chat({
    required this.rootId,
    required this.title,
    required this.lastActivity,
    required this.preview,
    required this.lastFromKraki,
    required this.thinking,
    this.step,
  });

  final String rootId;

  /// The first line of the opening question.
  final String title;
  final DateTime lastActivity;

  /// The first line of the newest post in the thread.
  final String preview;
  final bool lastFromKraki;
  final bool thinking;

  /// What Kraki is doing right now ("Checking Redmine tickets"), while it works.
  final String? step;

  static const int maxTitleLength = 80;

  /// Groups the DM's posts into chats, newest activity first. Every root post
  /// starts a chat; replies whose root isn't loaded are left out. Progress
  /// posts never become the preview: they give the chat its [step].
  static List<Chat> listFrom(Iterable<MmPost> posts, {required String krakiId}) {
    final all = posts.toList();
    final visible = all.where((p) => !p.isSystem && !p.isDeleted && !p.isProgress);
    final roots = <String, MmPost>{};
    final threads = <String, List<MmPost>>{};
    for (final p in visible) {
      if (p.isRoot) roots[p.id] = p;
      threads.putIfAbsent(p.threadId, () => []).add(p);
    }
    final chats = <Chat>[];
    roots.forEach((id, root) {
      final thread = threads[id]!;
      final newest = thread.reduce((a, b) {
        if (a.createAt != b.createAt) return a.createAt > b.createAt ? a : b;
        return a.id.compareTo(b.id) >= 0 ? a : b;
      });
      chats.add(Chat(
        rootId: id,
        title: titleFor(root.message),
        lastActivity: DateTime.fromMillisecondsSinceEpoch(newest.createAt),
        preview: firstLine(newest.message),
        lastFromKraki: newest.userId == krakiId,
        thinking: thread.any((p) => isKrakiThinkingOn(p, krakiId)) ||
            stepIn(all, id) != null,
        step: stepIn(all, id),
      ));
    });
    chats.sort((a, b) {
      final byTime = b.lastActivity.compareTo(a.lastActivity);
      return byTime != 0 ? byTime : b.rootId.compareTo(a.rootId);
    });
    return chats;
  }

  /// The chat's title: the opening question's first line, without a leading
  /// `@kraki`, cut to [maxTitleLength].
  static String titleFor(String message) {
    var line = firstLine(message);
    line = line.replaceFirst(RegExp(r'^@kraki\b[:,]?\s*', caseSensitive: false), '');
    if (line.isEmpty) return 'New chat';
    if (line.length > maxTitleLength) {
      line = '${line.substring(0, maxTitleLength - 1).trimRight()}…';
    }
    return line;
  }

  static String firstLine(String message) => message
      .split('\n')
      .map((l) => l.trim())
      .firstWhere((l) => l.isNotEmpty, orElse: () => '');
}
