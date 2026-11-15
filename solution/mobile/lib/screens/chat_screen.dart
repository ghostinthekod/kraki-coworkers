import 'package:flutter_markdown_plus/flutter_markdown_plus.dart';
import 'package:material_ui/material_ui.dart';
import 'package:url_launcher/url_launcher.dart';

import '../api/mattermost_client.dart';
import '../api/mm_types.dart';
import '../models/message.dart';
import '../state/kraki_session.dart';
import 'chats_screen.dart' show StatusBanner, confirmAndDeleteChat;
import 'emoji.dart';
import 'format.dart';
import 'theme.dart';

/// Example questions on an empty chat; tapping one sends it.
const _suggestions = [
  'Who owns the api-gateway service?',
  'What are the open PRs in foo/api-gateway?',
  'Is there a runbook for gateway 5xx errors?',
];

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

  Future<void> _send([String? preset]) async {
    final text = (preset ?? _input.text).trim();
    if (text.isEmpty || _sending) return;
    setState(() {
      _sending = true;
      _sendError = null;
    });
    try {
      final post = await widget.session.send(text, rootId: _rootId);
      if (preset == null) _input.clear();
      _rootId ??= post.id;
    } on ApiException catch (e) {
      _sendError = e.message;
    } catch (_) {
      _sendError = 'Couldn\'t send. Check your connection.';
    }
    if (mounted) setState(() => _sending = false);
  }

  Future<void> _delete() async {
    final rootId = _rootId;
    if (rootId == null) return;
    final chat = widget.session.chats.where((c) => c.rootId == rootId).firstOrNull;
    if (chat == null) return;
    if (await confirmAndDeleteChat(context, widget.session, chat) && mounted) {
      Navigator.of(context).pop();
    }
  }

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    return Scaffold(
      appBar: AppBar(
        titleSpacing: 0,
        actions: [
          if (_rootId != null)
            PopupMenuButton<void>(
              tooltip: 'More',
              itemBuilder: (_) => [
                PopupMenuItem(
                  onTap: _delete,
                  child: Row(children: [
                    Icon(Icons.delete_outline, size: 20, color: colors.error),
                    const SizedBox(width: 12),
                    Text('Delete chat', style: TextStyle(color: colors.error)),
                  ]),
                ),
              ],
            ),
        ],
        title: ListenableBuilder(
          listenable: widget.session,
          builder: (context, _) => Row(
            children: [
              Stack(
                clipBehavior: Clip.none,
                children: [
                  const KrakiAvatar(size: 38),
                  Positioned(
                    right: -1,
                    bottom: -1,
                    child: Container(
                      width: 12,
                      height: 12,
                      decoration: BoxDecoration(
                        color: widget.session.connected
                            ? const Color(0xFF2BC48A)
                            : colors.outline,
                        shape: BoxShape.circle,
                        border: Border.all(color: colors.surface, width: 2),
                      ),
                    ),
                  ),
                ],
              ),
              const SizedBox(width: 12),
              Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  const Text('Kraki'),
                  Text(
                    widget.session.connected ? 'Engineering coworker' : 'Connecting…',
                    style: Theme.of(context)
                        .textTheme
                        .labelMedium
                        ?.copyWith(color: colors.onSurfaceVariant),
                  ),
                ],
              ),
            ],
          ),
        ),
      ),
      body: SafeArea(
        child: ListenableBuilder(
          listenable: widget.session,
          builder: (context, _) {
            final rootId = _rootId;
            final messages =
                rootId == null ? const <Message>[] : widget.session.thread(rootId);
            // What Kraki is doing ("Checking Redmine tickets"), from the
            // connector's progress post; a step also means it is working.
            final step = rootId == null ? null : widget.session.step(rootId);
            final thinking = messages.any((m) => m.thinking) || step != null;
            return Column(
              children: [
                StatusBanner(session: widget.session),
                Expanded(
                  child: messages.isEmpty
                      ? _EmptyChat(onPick: _sending ? null : _send)
                      : ListView(
                          reverse: true,
                          padding: const EdgeInsets.fromLTRB(12, 12, 12, 4),
                          children: [
                            if (thinking) _ThinkingBubble(step: step),
                            for (final m in messages.reversed)
                              _Bubble(
                                message: m,
                                onAction: m.fromKraki ? widget.session.clickAction : null,
                              ),
                          ],
                        ),
                ),
                if (_sendError != null)
                  Padding(
                    padding: const EdgeInsets.symmetric(horizontal: 20, vertical: 4),
                    child: Text(_sendError!, style: TextStyle(color: colors.error)),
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

class _EmptyChat extends StatelessWidget {
  const _EmptyChat({required this.onPick});

  final void Function(String text)? onPick;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    return Center(
      child: SingleChildScrollView(
        padding: const EdgeInsets.all(24),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            const KrakiAvatar(size: 96),
            const SizedBox(height: 16),
            Text('What can I help with?',
                style: theme.textTheme.titleLarge
                    ?.copyWith(fontWeight: FontWeight.w700)),
            const SizedBox(height: 6),
            Text(
              'I read Gitea, Redmine and the wiki as you,\nso I only answer with what you can see.',
              textAlign: TextAlign.center,
              style: theme.textTheme.bodyMedium
                  ?.copyWith(color: theme.colorScheme.onSurfaceVariant),
            ),
            const SizedBox(height: 24),
            Wrap(
              alignment: WrapAlignment.center,
              spacing: 8,
              runSpacing: 8,
              children: [
                for (final s in _suggestions)
                  ActionChip(
                    label: Text(s),
                    onPressed: onPick == null ? null : () => onPick!(s),
                    shape: RoundedRectangleBorder(
                        borderRadius: BorderRadius.circular(20)),
                  ),
              ],
            ),
          ],
        ),
      ),
    );
  }
}

/// Mattermost-flavoured Markdown: a single newline is a line break, as in
/// every Mattermost client.
Widget _markdown(String text, ThemeData theme) => MarkdownBody(
      data: withEmoji(text),
      selectable: true,
      softLineBreak: true,
      styleSheet: _markdownStyle(theme),
      onTapLink: (text, href, title) {
        final uri = href == null ? null : Uri.tryParse(href);
        if (uri != null) launchUrl(uri, mode: LaunchMode.externalApplication);
      },
    );

/// The buttons of an interactive message (e.g. Approve / Reject).
class _ActionButtons extends StatefulWidget {
  const _ActionButtons({
    required this.postId,
    required this.actions,
    required this.onAction,
  });

  final String postId;
  final List<MmAction> actions;
  final Future<void> Function(String postId, String actionId) onAction;

  @override
  State<_ActionButtons> createState() => _ActionButtonsState();
}

class _ActionButtonsState extends State<_ActionButtons> {
  String? _busy;

  Future<void> _click(MmAction action) async {
    setState(() => _busy = action.id);
    try {
      await widget.onAction(widget.postId, action.id);
    } catch (e) {
      if (mounted) {
        ScaffoldMessenger.of(context).showSnackBar(SnackBar(
          content: Text(
              '${action.name} didn\'t go through: ${e is ApiException ? e.message : e}'),
        ));
      }
    }
    if (mounted) setState(() => _busy = null);
  }

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    return Wrap(
      spacing: 8,
      runSpacing: 8,
      children: [
        for (final a in widget.actions)
          _button(a, colors),
      ],
    );
  }

  Widget _button(MmAction a, ColorScheme colors) {
    final busy = _busy == a.id;
    final child = busy
        ? const SizedBox.square(
            dimension: 16, child: CircularProgressIndicator(strokeWidth: 2))
        : Text(a.name);
    final onPressed = _busy == null ? () => _click(a) : null;
    const shape = StadiumBorder();
    const size = Size(0, 40);
    switch (a.style) {
      case 'primary' || 'good':
        return FilledButton(
          style: FilledButton.styleFrom(minimumSize: size, shape: shape),
          onPressed: onPressed,
          child: child,
        );
      case 'danger':
        return OutlinedButton(
          style: OutlinedButton.styleFrom(
            minimumSize: size,
            shape: shape,
            foregroundColor: colors.error,
            side: BorderSide(color: colors.error),
          ),
          onPressed: onPressed,
          child: child,
        );
      default:
        return OutlinedButton(
          style: OutlinedButton.styleFrom(minimumSize: size, shape: shape),
          onPressed: onPressed,
          child: child,
        );
    }
  }
}

class _Bubble extends StatelessWidget {
  const _Bubble({required this.message, this.onAction});

  final Message message;

  /// Sends a button click; null hides the buttons.
  final Future<void> Function(String postId, String actionId)? onAction;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    final mine = !message.fromKraki;
    final maxWidth = MediaQuery.sizeOf(context).width * (mine ? 0.78 : 0.82);
    final time = Text(
      shortTime(message.createdAt),
      style: theme.textTheme.labelSmall?.copyWith(
        color: mine
            ? colors.onInverseSurface.withValues(alpha: 0.7)
            : colors.onSurfaceVariant,
      ),
    );

    if (mine) {
      return Align(
        alignment: Alignment.centerRight,
        child: Container(
          constraints: BoxConstraints(maxWidth: maxWidth),
          margin: const EdgeInsets.only(top: 6, bottom: 6, left: 48),
          padding: const EdgeInsets.fromLTRB(16, 11, 16, 8),
          decoration: BoxDecoration(
            color: colors.inverseSurface,
            borderRadius: const BorderRadius.only(
              topLeft: Radius.circular(20),
              topRight: Radius.circular(20),
              bottomLeft: Radius.circular(20),
              bottomRight: Radius.circular(6),
            ),
          ),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.end,
            mainAxisSize: MainAxisSize.min,
            children: [
              SelectableText(withEmoji(message.text),
                  style: TextStyle(color: colors.onInverseSurface, fontSize: 15, height: 1.35)),
              const SizedBox(height: 4),
              time,
            ],
          ),
        ),
      );
    }

    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 6),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.end,
        children: [
          const KrakiAvatar(size: 30),
          const SizedBox(width: 8),
          Flexible(
            child: Container(
              constraints: BoxConstraints(maxWidth: maxWidth),
              padding: const EdgeInsets.fromLTRB(16, 12, 16, 8),
              decoration: BoxDecoration(
                color: colors.surfaceContainerHigh,
                borderRadius: const BorderRadius.only(
                  topLeft: Radius.circular(20),
                  topRight: Radius.circular(20),
                  bottomLeft: Radius.circular(6),
                  bottomRight: Radius.circular(20),
                ),
              ),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                mainAxisSize: MainAxisSize.min,
                children: [
                  if (message.text.isNotEmpty) _markdown(message.text, theme),
                  for (final a in message.attachments) ...[
                    for (final part in [a.pretext, a.title, a.text])
                      if (part.isNotEmpty) ...[
                        const SizedBox(height: 6),
                        _markdown(part, theme),
                      ],
                    if (a.actions.isNotEmpty && onAction != null) ...[
                      const SizedBox(height: 10),
                      _ActionButtons(
                        postId: message.id,
                        actions: a.actions,
                        onAction: onAction!,
                      ),
                    ],
                  ],
                  const SizedBox(height: 4),
                  time,
                ],
              ),
            ),
          ),
          const SizedBox(width: 24),
        ],
      ),
    );
  }
}

MarkdownStyleSheet _markdownStyle(ThemeData theme) {
  final colors = theme.colorScheme;
  final body = theme.textTheme.bodyMedium?.copyWith(fontSize: 15, height: 1.4);
  // Only the overrides: MarkdownBody merges them onto its own defaults.
  return MarkdownStyleSheet(
    p: body,
    listBullet: body,
    strong: const TextStyle(fontWeight: FontWeight.w700),
    a: TextStyle(
      color: colors.primary,
      fontWeight: FontWeight.w600,
      decoration: TextDecoration.underline,
      decorationColor: colors.primary.withValues(alpha: 0.4),
    ),
    code: TextStyle(
      fontFamily: 'monospace',
      fontSize: 13,
      color: colors.onSecondaryContainer,
      backgroundColor: colors.secondaryContainer.withValues(alpha: 0.6),
    ),
    codeblockDecoration: BoxDecoration(
      color: colors.surfaceContainerHighest,
      borderRadius: BorderRadius.circular(12),
    ),
    blockSpacing: 10,
    h1: theme.textTheme.titleMedium?.copyWith(fontWeight: FontWeight.w700),
    h2: theme.textTheme.titleSmall?.copyWith(fontWeight: FontWeight.w700),
    h3: theme.textTheme.titleSmall?.copyWith(fontWeight: FontWeight.w700),
  );
}

class _ThinkingBubble extends StatelessWidget {
  const _ThinkingBubble({this.step});

  /// The step Kraki is on, shown under the dots; null shows the dots alone.
  final String? step;

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 6),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.end,
        children: [
          const KrakiAvatar(size: 30),
          const SizedBox(width: 8),
          Container(
            padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 14),
            decoration: BoxDecoration(
              color: colors.surfaceContainerHigh,
              borderRadius: const BorderRadius.only(
                topLeft: Radius.circular(20),
                topRight: Radius.circular(20),
                bottomLeft: Radius.circular(6),
                bottomRight: Radius.circular(20),
              ),
            ),
            child: Semantics(
              label: step == null ? 'Kraki is thinking' : 'Kraki: $step',
              child: ConstrainedBox(
                constraints: const BoxConstraints(maxWidth: 260),
                child: Column(
                  mainAxisSize: MainAxisSize.min,
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    TypingDots(color: colors.primary),
                    // A short fade, so quick steps don't flicker.
                    AnimatedSize(
                      duration: const Duration(milliseconds: 200),
                      alignment: Alignment.topLeft,
                      child: AnimatedSwitcher(
                        duration: const Duration(milliseconds: 250),
                        child: step == null
                            ? const SizedBox.shrink()
                            : Padding(
                                key: ValueKey(step),
                                padding: const EdgeInsets.only(top: 8),
                                child: Text(
                                  '$step…',
                                  style: Theme.of(context).textTheme.bodySmall?.copyWith(
                                      color: colors.onSurfaceVariant),
                                ),
                              ),
                      ),
                    ),
                  ],
                ),
              ),
            ),
          ),
        ],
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
    final colors = Theme.of(context).colorScheme;
    return Padding(
      padding: const EdgeInsets.fromLTRB(12, 6, 12, 12),
      child: Container(
        padding: const EdgeInsets.only(left: 6, right: 6),
        decoration: BoxDecoration(
          color: colors.surfaceContainerHigh,
          borderRadius: BorderRadius.circular(28),
        ),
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
                  hintText: 'Message Kraki…',
                  filled: false,
                  border: InputBorder.none,
                  enabledBorder: InputBorder.none,
                  focusedBorder: InputBorder.none,
                  contentPadding: EdgeInsets.symmetric(horizontal: 14, vertical: 16),
                ),
              ),
            ),
            Padding(
              padding: const EdgeInsets.only(bottom: 6),
              child: ListenableBuilder(
                listenable: controller,
                builder: (context, _) {
                  final empty = controller.text.trim().isEmpty;
                  return AnimatedContainer(
                    duration: const Duration(milliseconds: 150),
                    width: 42,
                    height: 42,
                    decoration: BoxDecoration(
                      shape: BoxShape.circle,
                      color: empty ? colors.surfaceContainerHighest : colors.inverseSurface,
                    ),
                    child: IconButton(
                      tooltip: 'Send',
                      padding: EdgeInsets.zero,
                      onPressed: sending || empty ? null : onSend,
                      icon: sending
                          ? SizedBox.square(
                              dimension: 18,
                              child: CircularProgressIndicator(
                                  strokeWidth: 2, color: colors.onInverseSurface))
                          : Icon(Icons.arrow_upward_rounded,
                              color: empty ? colors.outline : colors.onInverseSurface),
                    ),
                  );
                },
              ),
            ),
          ],
        ),
      ),
    );
  }
}
