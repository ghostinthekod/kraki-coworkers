import 'package:material_ui/material_ui.dart';

import '../models/chat.dart';
import '../state/app_state.dart';
import '../state/kraki_session.dart';
import 'chat_screen.dart';
import 'format.dart';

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

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(
        title: const Text('Kraki'),
        actions: [
          IconButton(
            tooltip: 'Sign out',
            icon: const Icon(Icons.logout),
            onPressed: widget.app.signOut,
          ),
        ],
      ),
      floatingActionButton: FloatingActionButton.extended(
        onPressed: () => _open(null),
        icon: const Icon(Icons.add_comment_outlined),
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
                      ? ListView(children: const [
                          SizedBox(height: 120),
                          Center(child: Text('No chats yet. Ask Kraki something.')),
                        ])
                      : ListView.separated(
                          padding: const EdgeInsets.only(bottom: 88),
                          itemCount: chats.length,
                          separatorBuilder: (_, _) => const Divider(height: 1),
                          itemBuilder: (_, i) =>
                              _ChatTile(chat: chats[i], onTap: _open),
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

class _ChatTile extends StatelessWidget {
  const _ChatTile({required this.chat, required this.onTap});

  final Chat chat;
  final void Function(String rootId) onTap;

  @override
  Widget build(BuildContext context) {
    final subtitle = chat.thinking
        ? 'Kraki is thinking…'
        : '${chat.lastFromKraki ? 'Kraki: ' : 'You: '}${chat.preview}';
    return ListTile(
      title: Text(chat.title, maxLines: 1, overflow: TextOverflow.ellipsis),
      subtitle: Text(subtitle, maxLines: 1, overflow: TextOverflow.ellipsis),
      trailing: Text(shortTime(chat.lastActivity),
          style: Theme.of(context).textTheme.bodySmall),
      onTap: () => onTap(chat.rootId),
    );
  }
}

/// A thin bar for "offline" or the last error.
class StatusBanner extends StatelessWidget {
  const StatusBanner({super.key, required this.session});

  final KrakiSession session;

  @override
  Widget build(BuildContext context) {
    final text = session.error ?? (session.connected ? null : 'Connecting…');
    if (text == null) return const SizedBox.shrink();
    final colors = Theme.of(context).colorScheme;
    return Container(
      width: double.infinity,
      color: session.error != null ? colors.errorContainer : colors.surfaceContainerHighest,
      padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 6),
      child: Text(text, style: Theme.of(context).textTheme.bodySmall),
    );
  }
}
