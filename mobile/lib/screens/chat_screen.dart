import 'package:flutter_markdown_plus/flutter_markdown_plus.dart';
import 'package:material_ui/material_ui.dart';
import 'package:url_launcher/url_launcher.dart';

import '../api/mattermost_client.dart';
import '../models/message.dart';
import '../state/kraki_session.dart';
import 'chats_screen.dart' show StatusBanner;
import 'format.dart';

/// One chat: a thread in the DM with Kraki. With no [rootId] it's a new chat
/// whose first message becomes the thread's root.
class ChatScreen extends StatefulWidget {
  const ChatScreen({super.key, required this.session, this.rootId});

  final KrakiSession session;
  final String? rootId;

  @override
  State<ChatScreen> createState() => _ChatScreenState();
}

class _ChatScreenState extends State<ChatScreen> {
  late String? _rootId = widget.rootId;
  final _input = TextEditingController();
  bool _sending = false;
  String? _sendError;

  @override
  void initState() {
    super.initState();
    final rootId = _rootId;
    if (rootId != null) widget.session.loadThread(rootId);
  }

  @override
  void dispose() {
    _input.dispose();
    super.dispose();
  }

  Future<void> _send() async {
    final text = _input.text.trim();
    if (text.isEmpty || _sending) return;
    setState(() {
      _sending = true;
      _sendError = null;
    });
    try {
      final post = await widget.session.send(text, rootId: _rootId);
      _input.clear();
      _rootId ??= post.id;
    } on ApiException catch (e) {
      _sendError = e.message;
    } catch (_) {
      _sendError = 'Couldn\'t send. Check your connection.';
    }
    if (mounted) setState(() => _sending = false);
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(title: const Text('Kraki')),
      body: SafeArea(
        child: ListenableBuilder(
          listenable: widget.session,
          builder: (context, _) {
            final rootId = _rootId;
            final messages =
                rootId == null ? const <Message>[] : widget.session.thread(rootId);
            final thinking = messages.any((m) => m.thinking);
            return Column(
              children: [
                StatusBanner(session: widget.session),
                Expanded(
                  child: messages.isEmpty
                      ? const Center(
                          child: Padding(
                          padding: EdgeInsets.all(24),
                          child: Text(
                            'Ask Kraki about code, tickets or the wiki. '
                            'It answers with what you can see.',
                            textAlign: TextAlign.center,
                          ),
                        ))
                      : ListView(
                          reverse: true,
                          padding: const EdgeInsets.all(12),
                          children: [
                            if (thinking) const _Thinking(),
                            for (final m in messages.reversed) _Bubble(message: m),
                          ],
                        ),
                ),
                if (_sendError != null)
                  Padding(
                    padding: const EdgeInsets.symmetric(horizontal: 16),
                    child: Text(_sendError!,
                        style: TextStyle(color: Theme.of(context).colorScheme.error)),
                  ),
                _Composer(controller: _input, sending: _sending, onSend: _send),
              ],
            );
          },
        ),
      ),
    );
  }
}

class _Bubble extends StatelessWidget {
  const _Bubble({required this.message});

  final Message message;

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    final mine = !message.fromKraki;
    final body = mine
        ? SelectableText(message.text,
            style: TextStyle(color: colors.onPrimaryContainer))
        : MarkdownBody(
            data: message.text,
            selectable: true,
            onTapLink: (text, href, title) {
              final uri = href == null ? null : Uri.tryParse(href);
              if (uri != null) launchUrl(uri, mode: LaunchMode.externalApplication);
            },
          );
    return Align(
      alignment: mine ? Alignment.centerRight : Alignment.centerLeft,
      child: ConstrainedBox(
        constraints: BoxConstraints(
            maxWidth: MediaQuery.sizeOf(context).width * (mine ? 0.8 : 0.92)),
        child: Container(
          margin: const EdgeInsets.symmetric(vertical: 4),
          padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 10),
          decoration: BoxDecoration(
            color: mine ? colors.primaryContainer : colors.surfaceContainerHigh,
            borderRadius: BorderRadius.circular(16),
          ),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            mainAxisSize: MainAxisSize.min,
            children: [
              body,
              const SizedBox(height: 4),
              Text(shortTime(message.createdAt),
                  style: Theme.of(context).textTheme.labelSmall),
            ],
          ),
        ),
      ),
    );
  }
}

class _Thinking extends StatelessWidget {
  const _Thinking();

  @override
  Widget build(BuildContext context) {
    return const Align(
      alignment: Alignment.centerLeft,
      child: Padding(
        padding: EdgeInsets.symmetric(vertical: 8, horizontal: 4),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            SizedBox.square(
                dimension: 14, child: CircularProgressIndicator(strokeWidth: 2)),
            SizedBox(width: 8),
            Text('Thinking…'),
          ],
        ),
      ),
    );
  }
}

class _Composer extends StatelessWidget {
  const _Composer({
    required this.controller,
    required this.sending,
    required this.onSend,
  });

  final TextEditingController controller;
  final bool sending;
  final VoidCallback onSend;

  @override
  Widget build(BuildContext context) {
    return Padding(
      padding: const EdgeInsets.fromLTRB(12, 8, 8, 12),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.end,
        children: [
          Expanded(
            child: TextField(
              controller: controller,
              minLines: 1,
              maxLines: 5,
              textInputAction: TextInputAction.send,
              onSubmitted: (_) => onSend(),
              decoration: const InputDecoration(
                hintText: 'Message Kraki',
                border: OutlineInputBorder(),
                isDense: true,
              ),
            ),
          ),
          const SizedBox(width: 8),
          IconButton.filled(
            tooltip: 'Send',
            onPressed: sending ? null : onSend,
            icon: sending
                ? const SizedBox.square(
                    dimension: 18, child: CircularProgressIndicator(strokeWidth: 2))
                : const Icon(Icons.send),
          ),
        ],
      ),
    );
  }
}
