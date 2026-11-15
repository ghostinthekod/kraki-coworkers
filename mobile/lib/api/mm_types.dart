// Wire types for the parts of the Mattermost REST and WebSocket APIs the app uses.
//
// Only the fields the app reads are kept. Everything is parsed defensively:
// Mattermost omits empty fields, so every read has a default.

import 'dart:convert';

/// Emoji the connector puts on the asker's post while Kraki works on it.
const String kThinkingEmoji = 'hourglass_flowing_sand';

/// Emoji the connector puts on the asker's post once Kraki has answered.
const String kDoneEmoji = 'white_check_mark';

/// Post prop that marks the connector's progress post in a thread ("⏳ Checking
/// Redmine tickets…", docs/tickets/P3.2-02). Its value is the job id. Such a
/// post is a status, not part of the conversation.
const String kProgressProp = 'coworker_progress';

class MmUser {
  const MmUser({required this.id, required this.username});

  final String id;
  final String username;

  factory MmUser.fromJson(Map<String, dynamic> json) => MmUser(
        id: json['id'] as String? ?? '',
        username: json['username'] as String? ?? '',
      );
}

class MmReaction {
  const MmReaction({
    required this.userId,
    required this.postId,
    required this.emojiName,
  });

  final String userId;
  final String postId;
  final String emojiName;

  factory MmReaction.fromJson(Map<String, dynamic> json) => MmReaction(
        userId: json['user_id'] as String? ?? '',
        postId: json['post_id'] as String? ?? '',
        emojiName: json['emoji_name'] as String? ?? '',
      );

  bool sameAs(MmReaction other) =>
      userId == other.userId &&
      postId == other.postId &&
      emojiName == other.emojiName;
}

/// A button on an interactive message (`props.attachments[].actions[]`). Mattermost keeps the
/// integration URL on the server; a client only sends the action id back.
class MmAction {
  const MmAction({required this.id, required this.name, this.style = ''});

  final String id;
  final String name;

  /// `primary`, `danger`, `good` or empty.
  final String style;

  factory MmAction.fromJson(Map<String, dynamic> json) => MmAction(
        id: json['id'] as String? ?? '',
        name: json['name'] as String? ?? '',
        style: json['style'] as String? ?? '',
      );
}

/// A message attachment: optional text around the post, and buttons.
class MmAttachment {
  const MmAttachment({
    this.pretext = '',
    this.title = '',
    this.text = '',
    this.actions = const [],
  });

  final String pretext;
  final String title;
  final String text;
  final List<MmAction> actions;

  bool get isEmpty =>
      pretext.isEmpty && title.isEmpty && text.isEmpty && actions.isEmpty;

  factory MmAttachment.fromJson(Map<String, dynamic> json) {
    final rawActions = json['actions'];
    return MmAttachment(
      pretext: json['pretext'] as String? ?? '',
      title: json['title'] as String? ?? '',
      text: json['text'] as String? ?? '',
      actions: rawActions is List
          ? rawActions
              .whereType<Map<String, dynamic>>()
              .map(MmAction.fromJson)
              // Only buttons; select menus aren't supported.
              .where((a) => a.id.isNotEmpty && a.name.isNotEmpty)
              .toList(growable: false)
          : const [],
    );
  }
}

class MmPost {
  const MmPost({
    required this.id,
    required this.channelId,
    required this.userId,
    required this.message,
    this.rootId = '',
    this.type = '',
    this.createAt = 0,
    this.updateAt = 0,
    this.deleteAt = 0,
    this.reactions = const [],
    this.attachments = const [],
    this.progressJob = '',
  });

  final String id;
  final String channelId;
  final String userId;

  /// Empty for a root post; the root post's id for a reply in a thread.
  final String rootId;
  final String message;

  /// Empty for a normal post; `system_*` for join/leave and similar notices.
  final String type;

  /// Milliseconds since the epoch, as Mattermost sends them.
  final int createAt;
  final int updateAt;
  final int deleteAt;
  final List<MmReaction> reactions;

  /// `props.attachments`: e.g. a draft ticket with Approve / Reject buttons.
  final List<MmAttachment> attachments;

  /// `props.coworker_progress`: the job id on a progress post, else empty.
  final String progressJob;

  bool get isRoot => rootId.isEmpty;
  bool get isSystem => type.startsWith('system_');
  bool get isDeleted => deleteAt > 0;

  /// The connector's progress post for a question Kraki is working on.
  bool get isProgress => progressJob.isNotEmpty;

  /// The step a progress post shows ("Checking Redmine tickets"), without the
  /// ⏳ and the trailing …; null when it isn't one, or once it reads "Done.".
  String? get progressLabel {
    if (!isProgress) return null;
    final text = message.trim();
    if (!text.startsWith('⏳')) return null;
    final label = text.substring('⏳'.length).trim().replaceFirst(RegExp(r'(…|\.\.\.)$'), '').trim();
    return label.isEmpty ? null : label;
  }

  /// The id of the thread this post belongs to.
  String get threadId => isRoot ? id : rootId;

  factory MmPost.fromJson(Map<String, dynamic> json) {
    final metadata = json['metadata'];
    final rawReactions =
        metadata is Map<String, dynamic> ? metadata['reactions'] : null;
    final props = json['props'];
    final rawAttachments =
        props is Map<String, dynamic> ? props['attachments'] : null;
    return MmPost(
      id: json['id'] as String? ?? '',
      channelId: json['channel_id'] as String? ?? '',
      userId: json['user_id'] as String? ?? '',
      rootId: json['root_id'] as String? ?? '',
      message: json['message'] as String? ?? '',
      type: json['type'] as String? ?? '',
      createAt: (json['create_at'] as num?)?.toInt() ?? 0,
      updateAt: (json['update_at'] as num?)?.toInt() ?? 0,
      deleteAt: (json['delete_at'] as num?)?.toInt() ?? 0,
      reactions: rawReactions is List
          ? rawReactions
              .whereType<Map<String, dynamic>>()
              .map(MmReaction.fromJson)
              .toList(growable: false)
          : const [],
      attachments: rawAttachments is List
          ? rawAttachments
              .whereType<Map<String, dynamic>>()
              .map(MmAttachment.fromJson)
              .where((a) => !a.isEmpty)
              .toList(growable: false)
          : const [],
      progressJob: props is Map<String, dynamic>
          ? (props[kProgressProp] as String? ?? '')
          : '',
    );
  }

  MmPost withReactions(List<MmReaction> reactions) => MmPost(
        id: id,
        channelId: channelId,
        userId: userId,
        rootId: rootId,
        message: message,
        type: type,
        createAt: createAt,
        updateAt: updateAt,
        deleteAt: deleteAt,
        reactions: List.unmodifiable(reactions),
        attachments: attachments,
        progressJob: progressJob,
      );

  /// True when [userId] has put [emoji] on this post.
  bool hasReaction(String userId, String emoji) =>
      reactions.any((r) => r.userId == userId && r.emojiName == emoji);
}

/// The `{order, posts}` shape Mattermost returns for channel posts and threads.
class MmPostList {
  const MmPostList({required this.order, required this.posts});

  final List<String> order;
  final Map<String, MmPost> posts;

  factory MmPostList.fromJson(Map<String, dynamic> json) {
    final rawPosts = json['posts'];
    final posts = <String, MmPost>{};
    if (rawPosts is Map<String, dynamic>) {
      rawPosts.forEach((id, value) {
        if (value is Map<String, dynamic>) posts[id] = MmPost.fromJson(value);
      });
    }
    final rawOrder = json['order'];
    return MmPostList(
      order: rawOrder is List ? rawOrder.whereType<String>().toList() : [],
      posts: posts,
    );
  }
}

/// One message from the Mattermost WebSocket.
class MmEvent {
  const MmEvent({
    required this.event,
    this.data = const {},
    this.broadcast = const {},
  });

  final String event;
  final Map<String, dynamic> data;
  final Map<String, dynamic> broadcast;

  String get channelId => broadcast['channel_id'] as String? ?? '';

  /// Parses one WebSocket frame. Returns null for replies to our own
  /// requests (they carry `seq_reply`, not `event`) and for anything malformed.
  static MmEvent? tryParse(Object? frame) {
    if (frame is! String) return null;
    try {
      final json = jsonDecode(frame);
      if (json is! Map<String, dynamic>) return null;
      final event = json['event'];
      if (event is! String) return null;
      final data = json['data'];
      final broadcast = json['broadcast'];
      return MmEvent(
        event: event,
        data: data is Map<String, dynamic> ? data : const {},
        broadcast: broadcast is Map<String, dynamic> ? broadcast : const {},
      );
    } on FormatException {
      return null;
    }
  }

  /// The post in a `posted` / `post_edited` / `post_deleted` event.
  /// Mattermost sends it as a JSON string inside `data.post`.
  MmPost? get post => _nested('post', MmPost.fromJson);

  /// The reaction in a `reaction_added` / `reaction_removed` event.
  MmReaction? get reaction => _nested('reaction', MmReaction.fromJson);

  T? _nested<T>(String key, T Function(Map<String, dynamic>) parse) {
    final raw = data[key];
    try {
      final json = raw is String ? jsonDecode(raw) : raw;
      return json is Map<String, dynamic> ? parse(json) : null;
    } on FormatException {
      return null;
    }
  }
}
