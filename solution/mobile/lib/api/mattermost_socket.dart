// WebSocket client for Mattermost's event stream (`/api/v4/websocket`).
//
// Connects, authenticates with the session token, emits events, and
// reconnects with backoff when the connection drops. Mattermost sends a
// `hello` event after each successful authentication; the session uses it as
// the cue to fetch whatever it missed while disconnected.

import 'dart:async';
import 'dart:convert';
import 'dart:math';

import 'package:flutter/foundation.dart';
import 'package:web_socket_channel/web_socket_channel.dart';

import 'mm_types.dart';

typedef SocketConnector = WebSocketChannel Function(Uri uri);

/// The first frame sent on a new connection.
String authenticationChallenge(String token, int seq) => jsonEncode({
      'seq': seq,
      'action': 'authentication_challenge',
      'data': {'token': token},
    });

/// Delay before reconnect attempt number [attempt] (0-based): 1 s, 2 s, 4 s…
/// capped at [max].
Duration reconnectDelay(int attempt, {Duration max = const Duration(seconds: 30)}) {
  final seconds = pow(2, min(attempt, 10)).toInt();
  final delay = Duration(seconds: seconds);
  return delay > max ? max : delay;
}

class MattermostSocket {
  MattermostSocket({
    required this.url,
    required this.token,
    SocketConnector? connect,
  }) : _connect = connect ?? WebSocketChannel.connect;

  final Uri url;
  final String token;
  final SocketConnector _connect;

  final _events = StreamController<MmEvent>.broadcast();

  /// True between a `hello` event and the connection dropping.
  final ValueNotifier<bool> connected = ValueNotifier(false);

  Stream<MmEvent> get events => _events.stream;

  WebSocketChannel? _channel;
  StreamSubscription<Object?>? _subscription;
  Timer? _retry;
  int _attempt = 0;
  int _seq = 0;
  bool _closed = false;

  void start() {
    _closed = false;
    _open();
  }

  Future<void> _open() async {
    if (_closed) return;
    final channel = _connect(url);
    _channel = channel;
    try {
      await channel.ready;
    } catch (_) {
      _dropped(channel);
      return;
    }
    if (_closed || _channel != channel) {
      await channel.sink.close();
      return;
    }
    channel.sink.add(authenticationChallenge(token, ++_seq));
    _subscription = channel.stream.listen(
      (frame) {
        final event = MmEvent.tryParse(frame);
        if (event == null) return;
        if (event.event == 'hello') {
          _attempt = 0;
          connected.value = true;
        }
        _events.add(event);
      },
      onError: (Object _) => _dropped(channel),
      onDone: () => _dropped(channel),
      cancelOnError: true,
    );
  }

  void _dropped(WebSocketChannel channel) {
    if (_channel != channel) return; // a stale connection
    _channel = null;
    _subscription?.cancel();
    _subscription = null;
    connected.value = false;
    if (_closed) return;
    _retry?.cancel();
    _retry = Timer(reconnectDelay(_attempt++), _open);
  }

  /// Reconnects now instead of waiting for the backoff timer, e.g. when the
  /// app comes back to the foreground.
  void reconnectNow() {
    if (_closed || _channel != null) return;
    _retry?.cancel();
    _open();
  }

  Future<void> close() async {
    _closed = true;
    _retry?.cancel();
    final channel = _channel;
    _channel = null;
    await _subscription?.cancel();
    _subscription = null;
    await channel?.sink.close();
    connected.value = false;
    await _events.close();
    connected.dispose();
  }
}
