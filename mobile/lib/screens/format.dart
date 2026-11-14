String _two(int n) => n.toString().padLeft(2, '0');

/// `14:05` for today, `2026-11-12` otherwise.
String shortTime(DateTime time, {DateTime? now}) {
  final today = now ?? DateTime.now();
  final sameDay = time.year == today.year &&
      time.month == today.month &&
      time.day == today.day;
  return sameDay
      ? '${_two(time.hour)}:${_two(time.minute)}'
      : '${time.year}-${_two(time.month)}-${_two(time.day)}';
}
