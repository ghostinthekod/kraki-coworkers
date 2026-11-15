import '../api/mm_types.dart';

/// One post in a chat, as the chat screen shows it.
class Message {
  const Message({
    required this.id,
    required this.text,
    required this.fromKraki,
    required this.createdAt,
    this.thinking = false,
    this.attachments = const [],
  });

  final String id;

  /// Markdown for Kraki's answers, plain text for the person's own posts.
  final String text;
  final bool fromKraki;
  final DateTime createdAt;

  /// Kraki has put ⏳ on this post and not yet ✅: an answer is on its way.
  final bool thinking;

  /// Extra text and buttons (e.g. Approve / Reject on a draft ticket).
  final List<MmAttachment> attachments;

  /// The posts of the thread rooted at [rootId], oldest first. System
  /// messages, deleted posts and progress posts are left out.
  static List<Message> threadFrom(
    Iterable<MmPost> posts,
    String rootId, {
    required String krakiId,
  }) {
    final inThread = posts
        .where((p) => (p.id == rootId || p.rootId == rootId) &&
            !p.isSystem &&
            !p.isDeleted &&
            !p.isProgress)
        .toList()
      ..sort((a, b) {
        final byTime = a.createAt.compareTo(b.createAt);
        return byTime != 0 ? byTime : a.id.compareTo(b.id);
      });
    return [
      for (final p in inThread)
        Message(
          id: p.id,
          text: p.message,
          fromKraki: p.userId == krakiId,
          createdAt: DateTime.fromMillisecondsSinceEpoch(p.createAt),
          thinking: isKrakiThinkingOn(p, krakiId),
          attachments: p.attachments,
        ),
    ];
  }
}

/// The step Kraki is on in the thread rooted at [rootId] ("Checking Redmine
/// tickets"), from the newest progress post there; null when there is none.
/// The connector edits that post as steps come in and deletes it once the
/// answer is posted, so this follows `post_edited` and `post_deleted`.
String? stepIn(Iterable<MmPost> posts, String rootId) {
  MmPost? newest;
  for (final p in posts) {
    if (p.rootId != rootId || !p.isProgress || p.isDeleted) continue;
    if (newest == null || p.createAt > newest.createAt) newest = p;
  }
  return newest?.progressLabel;
}

/// True when Kraki has started on [post] and not finished: its ⏳ reaction is
/// there and its ✅ is not. The connector removes ⏳ and adds ✅ when it
/// answers, so either change ends "thinking".
bool isKrakiThinkingOn(MmPost post, String krakiId) =>
    post.userId != krakiId &&
    post.hasReaction(krakiId, kThinkingEmoji) &&
    !post.hasReaction(krakiId, kDoneEmoji);
