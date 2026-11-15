import 'package:flutter_test/flutter_test.dart';
import 'package:foo_chat/screens/emoji.dart';

void main() {
  test('the filed-ticket line from the connector gets its check mark', () {
    expect(
      withEmoji(':white_check_mark: **Filed** [#661 kraki](http://localhost:3080/issues/661)'),
      '✅ **Filed** [#661 kraki](http://localhost:3080/issues/661)',
    );
  });

  test('common codes, several in one line', () {
    expect(withEmoji('Nice :+1: :tada:'), 'Nice 👍 🎉');
    expect(withEmoji(':hourglass_flowing_sand: working'), '⏳ working');
  });

  test('unknown codes, times and URLs stay as typed', () {
    for (final s in [
      ':not_an_emoji:',
      'meet at 10:30:00',
      'http://localhost:3080/issues/661',
      'a: b: c',
    ]) {
      expect(withEmoji(s), s);
    }
  });

  test('code keeps its text', () {
    expect(withEmoji('`:x:` and :x:'), '`:x:` and ❌');
    expect(withEmoji('```\n:tada:\n```\n:tada:'), '```\n:tada:\n```\n🎉');
  });
}
