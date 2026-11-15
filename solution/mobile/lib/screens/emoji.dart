// Mattermost writes emoji as short codes (`:white_check_mark:`) and its own
// clients draw them. The connector uses a few in Kraki's posts, and people use
// more, so the common ones are turned into Unicode here. Unknown codes and
// anything inside `code` stay as they are.

const Map<String, String> _emoji = {
  'white_check_mark': '✅',
  'heavy_check_mark': '✔️',
  'hourglass_flowing_sand': '⏳',
  'hourglass': '⌛',
  'x': '❌',
  'warning': '⚠️',
  'no_entry': '⛔',
  'no_entry_sign': '🚫',
  'information_source': 'ℹ️',
  'exclamation': '❗',
  'question': '❓',
  'bulb': '💡',
  'memo': '📝',
  'pencil': '📝',
  'lock': '🔒',
  'key': '🔑',
  'link': '🔗',
  'mag': '🔍',
  'calendar': '📅',
  'ticket': '🎫',
  'rocket': '🚀',
  'tada': '🎉',
  'fire': '🔥',
  'eyes': '👀',
  'wave': '👋',
  'pray': '🙏',
  'clap': '👏',
  '+1': '👍',
  'thumbsup': '👍',
  '-1': '👎',
  'thumbsdown': '👎',
  'ok_hand': '👌',
  'smile': '😄',
  'smiley': '😃',
  'grinning': '😀',
  'blush': '😊',
  'slightly_smiling_face': '🙂',
  'wink': '😉',
  'joy': '😂',
  'thinking': '🤔',
  'thinking_face': '🤔',
  'confused': '😕',
  'disappointed': '😞',
  'heart': '❤️',
  'star': '⭐',
  'sparkles': '✨',
  'red_circle': '🔴',
  'large_green_circle': '🟢',
  'large_yellow_circle': '🟡',
  'robot': '🤖',
  'octopus': '🐙',
};

final _code = RegExp(r':([a-z0-9_+\-]+):');

/// Code spans and fenced blocks, which keep their text as typed.
final _codeParts = RegExp(r'```[\s\S]*?```|`[^`\n]*`');

/// Replaces known `:short_code:`s with emoji, outside code.
String withEmoji(String text) {
  if (!text.contains(':')) return text;
  final out = StringBuffer();
  var last = 0;
  for (final m in _codeParts.allMatches(text)) {
    out
      ..write(_replace(text.substring(last, m.start)))
      ..write(m[0]);
    last = m.end;
  }
  out.write(_replace(text.substring(last)));
  return out.toString();
}

String _replace(String s) =>
    s.replaceAllMapped(_code, (m) => _emoji[m[1]] ?? m[0]!);
