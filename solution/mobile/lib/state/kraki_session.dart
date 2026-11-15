// Everything the signed-in person has with Kraki: the DM's posts, kept up to
// date from the REST API and the WebSocket. Chats and threads are derived
// from that one map of posts, so there is a single source of truth.

import 'dart:async';

import 'package:flutter/foundation.dart';

import '../api/mattermost_client.dart';
import '../api/mattermost_socket.dart';
import '../api/mm_types.dart';
import '../models/chat.dart';
import '../models/message.dart';

class KrakiSession extends ChangeNotifier {
  KrakiSession({
    required this.client,
    required this.me,
    required this.kraki,
    required this.channelId,
    this.socketFactory,
  });

  final MattermostClient client;
  final MmUser me;
  final MmUser kraki;

  /// The DM channel between [me] and [kraki].
  final String channelId;

  /// Opens the WebSocket; null in tests.
  final MattermostSocket? Function()? socketFactory;
  MattermostSocket? _socket;
  StreamSubscription<MmEvent>? _socketSub;

  final Map<String, MmPost> _posts = {};

  /// Newest create/update time seen, for `?since=` after a reconnect.
  int _lastSeen = 0;
  bool _disposed = false;

  String? error;
  bool connected = false;

  List<Chat> get chats => Chat.listFrom(_posts.values, krakiId: kraki.id);

  List<Message> thread(String rootId) =>
      Message.threadFrom(_posts.values, rootId, krakiId: kraki.id);

  /// What Kraki is doing in that chat right now, if it says (P3.2-02).
  String? step(String rootId) => stepIn(_posts.values, rootId);

  Future<void> start() async {
    await refresh();
    final socket = socketFactory?.call();
    if (socket == null) return;
    _socket = socket;
    socket.connected.addListener(_onConnectedChanged);
    _socketSub = socket.events.listen(applyEvent);
    socket.start();
  }

  void _onConnectedChanged() {
    connected = _socket?.connected.value ?? false;
    _notify();
  }

  void reconnectNow() => _socket?.reconnectNow();

  /// The newest page of the DM.
  Future<void> refresh() => _guard(() async {
        final list = await client.channelPosts(channelId);
        _merge(list.posts.values);
      });

  /// The whole thread, in case it started before the newest page.
  Future<void> loadThread(String rootId) => _guard(() async {
        final list = await client.thread(rootId);
        _merge(list.posts.values);
      });

  /// Everything changed since the last post seen. Runs on every WebSocket
  /// `hello`, which covers both the first connect and reconnects.
  Future<void> catchUp() async {
    if (_lastSeen == 0) return refresh();
    await _guard(() async {
      final list = await client.channelPosts(channelId, since: _lastSeen);
      _merge(list.posts.values);
    });
  }

  /// Posts [text]. Without [rootId] it starts a new chat; with it, it's a
  /// follow-up in that chat's thread so Kraki sees the earlier turns.
  Future<MmPost> send(String text, {String? rootId}) async {
    final post = await client.createPost(
        channelId: channelId, message: text, rootId: rootId);
    _merge([post], keepReactions: true);
    return post;
  }

  /// Clicks a button on an interactive message. The integration usually
  /// answers by editing the post (e.g. "Approved by …"), which arrives as a
  /// `post_edited` event; reload the post too in case that event is missed.
  Future<void> clickAction(String postId, String actionId) async {
    await client.doPostAction(postId, actionId);
    final rootId = _posts[postId]?.threadId;
    if (rootId != null) await loadThread(rootId);
  }

  /// Deletes a chat: its root post, which takes the whole thread with it.
  Future<void> deleteChat(String rootId) async {
    await client.deletePost(rootId);
    _posts.removeWhere((id, p) => id == rootId || p.rootId == rootId);
    _notify();
  }

  @visibleForTesting
  void applyEvent(MmEvent event) {
    switch (event.event) {
      case 'hello':
        unawaited(catchUp());
      case 'posted' || 'post_edited':
        final post = event.post;
        if (post != null && post.channelId == channelId) {
          // These events' posts may lack reaction metadata; keep what we have.
          _merge([post], keepReactions: true);
        }
      case 'post_deleted':
        final post = event.post;
        if (post == null) return;
        // A deleted root takes its thread with it (e.g. deleted on another device).
        final before = _posts.length;
        _posts.removeWhere((id, p) => id == post.id || (post.isRoot && p.rootId == post.id));
        if (_posts.length != before) _notify();
      case 'reaction_added' || 'reaction_removed':
        final reaction = event.reaction;
        final post = reaction == null ? null : _posts[reaction.postId];
        if (reaction == null || post == null) return;
        final others =
            post.reactions.where((r) => !r.sameAs(reaction)).toList();
        _posts[post.id] = post.withReactions(
            event.event == 'reaction_added' ? [...others, reaction] : others);
        _notify();
    }
  }

  void _merge(Iterable<MmPost> posts, {bool keepReactions = false}) {
    for (final post in posts) {
      _lastSeen = [_lastSeen, post.createAt, post.updateAt, post.deleteAt]
          .reduce((a, b) => a > b ? a : b);
      if (post.isDeleted) {
        _posts.remove(post.id);
        continue;
      }
      final existing = _posts[post.id];
      _posts[post.id] = keepReactions &&
              existing != null &&
              post.reactions.isEmpty
          ? post.withReactions(existing.reactions)
          : post;
    }
    _notify();
  }

  Future<void> _guard(Future<void> Function() body) async {
    try {
      await body();
      if (error != null) {
        error = null;
        _notify();
      }
    } on ApiException catch (e) {
      error = e.message;
      _notify();
    } catch (e) {
      error = 'Can\'t reach Mattermost';
      _notify();
    }
  }

  void _notify() {
    if (!_disposed) notifyListeners();
  }

  @override
  void dispose() {
    _disposed = true;
    _socketSub?.cancel();
    _socket?.connected.removeListener(_onConnectedChanged);
    _socket?.close();
    super.dispose();
  }
}
