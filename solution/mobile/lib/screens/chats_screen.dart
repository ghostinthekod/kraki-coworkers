import 'package:material_ui/material_ui.dart';

import '../api/mattermost_client.dart';
import '../models/chat.dart';
import '../state/app_state.dart';
import '../state/kraki_session.dart';
import 'chat_screen.dart';
import 'emoji.dart';
import 'format.dart';
import 'theme.dart';

class ChatsScreen extends StatefulWidget {
  const ChatsScreen({super.key, required this.app, required this.session});

  final AppState app;
  final KrakiSession session;

  @override
  State<ChatsScreen> createState() => _ChatsScreenState();
}

class _ChatsScreenState extends State<ChatsScreen> with WidgetsBindingObserver {
  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    super.dispose();
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state == AppLifecycleState.resumed) widget.session.reconnectNow();
  }

  void _open(String? rootId) {
    Navigator.of(context).push(MaterialPageRoute<void>(
      builder: (_) => ChatScreen(session: widget.session, rootId: rootId),
    ));
  }

  Future<bool> _confirmDelete(Chat chat) =>
      confirmAndDeleteChat(context, widget.session, chat);

  Future<void> _showActions(Chat chat) async {
    final delete = await showModalBottomSheet<bool>(
      context: context,
      showDragHandle: true,
      builder: (context) => SafeArea(
        child: ListTile(
          leading: Icon(Icons.delete_outline, color: Theme.of(context).colorScheme.error),
          title: const Text('Delete chat'),
          onTap: () => Navigator.pop(context, true),
        ),
      ),
    );
    if (delete == true) await _confirmDelete(chat);
  }

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    return Scaffold(
      appBar: AppBar(
        titleSpacing: 20,
        title: const Text('Chats'),
        actions: [
          PopupMenuButton<void>(
            tooltip: 'Account',
            offset: const Offset(0, 48),
            itemBuilder: (_) => [
              PopupMenuItem(
                enabled: false,
                child: Text('Signed in as ${widget.session.me.username}'),
              ),
              PopupMenuItem(
                onTap: widget.app.signOut,
                child: const Row(children: [
                  Icon(Icons.logout, size: 20),
                  SizedBox(width: 12),
                  Text('Sign out'),
                ]),
              ),
            ],
            child: Padding(
              padding: const EdgeInsets.symmetric(horizontal: 16),
              child: CircleAvatar(
                radius: 17,
                backgroundColor: colors.secondaryContainer,
                child: Text(
                  initials(widget.session.me.username),
                  style: TextStyle(
                      fontSize: 13,
                      fontWeight: FontWeight.w700,
                      color: colors.onSecondaryContainer),
                ),
              ),
            ),
          ),
        ],
      ),
      floatingActionButton: FloatingActionButton.extended(
        onPressed: () => _open(null),
        icon: const Icon(Icons.edit_outlined),
        label: const Text('New chat'),
      ),
      body: ListenableBuilder(
        listenable: widget.session,
        builder: (context, _) {
          final session = widget.session;
          final chats = session.chats;
          return Column(
            children: [
              StatusBanner(session: session),
              Expanded(
                child: RefreshIndicator(
                  onRefresh: session.refresh,
                  child: chats.isEmpty
                      ? ListView(children: [
                          const SizedBox(height: 96),
                          const Center(child: KrakiAvatar(size: 96)),
                          const SizedBox(height: 16),
                          Center(
                            child: Text('No chats yet',
                                style: Theme.of(context).textTheme.titleMedium),
                          ),
                          const SizedBox(height: 4),
                          Center(
                            child: Text('Tap "New chat" to ask Kraki something.',
                                style: TextStyle(color: colors.onSurfaceVariant)),
                          ),
                        ])
                      : ListView.builder(
                          padding: const EdgeInsets.fromLTRB(12, 4, 12, 96),
                          itemCount: chats.length,
                          itemBuilder: (_, i) {
                            final chat = chats[i];
                            return Dismissible(
                              key: ValueKey(chat.rootId),
                              direction: DismissDirection.endToStart,
                              confirmDismiss: (_) => _confirmDelete(chat),
                              background: Container(
                                margin: const EdgeInsets.symmetric(vertical: 4),
                                padding: const EdgeInsets.only(right: 24),
                                alignment: Alignment.centerRight,
                                decoration: BoxDecoration(
                                  color: colors.errorContainer,
                                  borderRadius: BorderRadius.circular(20),
                                ),
                                child: Icon(Icons.delete_outline,
                                    color: colors.onErrorContainer),
                              ),
                              child: _ChatTile(
                                chat: chat,
                                onTap: _open,
                                onLongPress: () => _showActions(chat),
                                onDelete: () => _confirmDelete(chat),
                              ),
                            );
                          },
                        ),
                ),
              ),
            ],
          );
        },
      ),
    );
  }
}

/// `lee.kowalski` -> `LK`.
String initials(String username) {
  final parts = username.split(RegExp(r'[._\-\s]+')).where((p) => p.isNotEmpty);
  return parts.take(2).map((p) => p[0].toUpperCase()).join();
}

class _ChatTile extends StatelessWidget {
  const _ChatTile({
    required this.chat,
    required this.onTap,
    this.onLongPress,
    this.onDelete,
  });

  final Chat chat;
  final void Function(String rootId) onTap;
  final VoidCallback? onLongPress;
  final VoidCallback? onDelete;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 4),
      child: Material(
        color: colors.surfaceContainerLow,
        borderRadius: BorderRadius.circular(20),
        child: InkWell(
          borderRadius: BorderRadius.circular(20),
          onTap: () => onTap(chat.rootId),
          onLongPress: onLongPress,
          child: Padding(
            padding: const EdgeInsets.all(14),
            child: Row(
              children: [
                const KrakiAvatar(size: 44),
                const SizedBox(width: 14),
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Row(
                        children: [
                          Expanded(
                            child: Text(withEmoji(chat.title),
                                maxLines: 1,
                                overflow: TextOverflow.ellipsis,
                                style: theme.textTheme.titleSmall
                                    ?.copyWith(fontWeight: FontWeight.w700)),
                          ),
                          const SizedBox(width: 8),
                          Text(shortTime(chat.lastActivity),
                              style: theme.textTheme.labelSmall
                                  ?.copyWith(color: colors.onSurfaceVariant)),
                        ],
                      ),
                      const SizedBox(height: 4),
                      chat.thinking
                          ? Row(children: [
                              TypingDots(size: 5, color: colors.primary),
                              const SizedBox(width: 8),
                              Expanded(
                                child: AnimatedSwitcher(
                                  duration: const Duration(milliseconds: 250),
                                  layoutBuilder: (current, previous) => Stack(
                                      alignment: Alignment.centerLeft,
                                      children: [...previous, ?current]),
                                  child: Text(
                                      chat.step == null
                                          ? 'Kraki is thinking'
                                          : '${chat.step}…',
                                      key: ValueKey(chat.step),
                                      maxLines: 1,
                                      overflow: TextOverflow.ellipsis,
                                      style: TextStyle(
                                          color: colors.primary,
                                          fontWeight: FontWeight.w500)),
                                ),
                              ),
                            ])
                          : Text(
                              '${chat.lastFromKraki ? '' : 'You: '}${plainPreview(withEmoji(chat.preview))}',
                              maxLines: 2,
                              overflow: TextOverflow.ellipsis,
                              style: theme.textTheme.bodyMedium
                                  ?.copyWith(color: colors.onSurfaceVariant),
                            ),
                    ],
                  ),
                ),
                if (onDelete != null) ...[
                  const SizedBox(width: 4),
                  IconButton(
                    tooltip: 'Delete chat',
                    visualDensity: VisualDensity.compact,
                    icon: Icon(Icons.delete_outline, color: colors.onSurfaceVariant),
                    onPressed: onDelete,
                  ),
                ],
              ],
            ),
          ),
        ),
      ),
    );
  }
}

/// Strips the most common Markdown marks so previews read as plain text.
String plainPreview(String markdown) => markdown
    .replaceAllMapped(RegExp(r'\[([^\]]+)\]\([^)]*\)'), (m) => m[1]!)
    .replaceAll(RegExp(r'[*_`#>]+'), '')
    .trim();

/// A thin bar for "offline" or the last error.
class StatusBanner extends StatelessWidget {
  const StatusBanner({super.key, required this.session});

  final KrakiSession session;

  @override
  Widget build(BuildContext context) {
    final text = session.error ?? (session.connected ? null : 'Connecting…');
    final colors = Theme.of(context).colorScheme;
    return AnimatedSize(
      duration: const Duration(milliseconds: 200),
      child: text == null
          ? const SizedBox(width: double.infinity)
          : Container(
              width: double.infinity,
              margin: const EdgeInsets.fromLTRB(12, 0, 12, 8),
              padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 8),
              decoration: BoxDecoration(
                color: session.error != null
                    ? colors.errorContainer
                    : colors.surfaceContainerHighest,
                borderRadius: BorderRadius.circular(12),
              ),
              child: Text(text, style: Theme.of(context).textTheme.bodySmall),
            ),
    );
  }
}

/// Asks, then deletes the chat. Returns true when it's gone.
Future<bool> confirmAndDeleteChat(
    BuildContext context, KrakiSession session, Chat chat) async {
  final ok = await showDialog<bool>(
    context: context,
    builder: (context) => AlertDialog(
      title: const Text('Delete this chat?'),
      content: Text(
          '"${chat.title}" and Kraki\'s answers will be deleted from Mattermost. '
          'This can\'t be undone.'),
      actions: [
        TextButton(
          onPressed: () => Navigator.pop(context, false),
          child: const Text('Cancel'),
        ),
        FilledButton(
          style: FilledButton.styleFrom(
            minimumSize: const Size(0, 40),
            backgroundColor: Theme.of(context).colorScheme.error,
            foregroundColor: Theme.of(context).colorScheme.onError,
          ),
          onPressed: () => Navigator.pop(context, true),
          child: const Text('Delete'),
        ),
      ],
    ),
  );
  if (ok != true) return false;
  try {
    await session.deleteChat(chat.rootId);
    return true;
  } catch (e) {
    if (context.mounted) {
      ScaffoldMessenger.of(context).showSnackBar(
        SnackBar(content: Text('Couldn\'t delete: ${e is ApiException ? e.message : e}')),
      );
    }
    return false;
  }
}
