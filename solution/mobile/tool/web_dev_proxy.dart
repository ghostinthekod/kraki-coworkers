// Dev-only proxy for trying the app in a browser.
//
//   dart run tool/web_dev_proxy.dart [--port 8098] [--app http://localhost:8099]
//                                    [--mattermost http://localhost:8065]
//
// Serves one origin: `/api/...` goes to Mattermost, everything else to the
// Flutter web dev server. One origin means no CORS, the login response's
// `Token` header stays readable, and the WebSocket works: Mattermost refuses
// browser WebSockets whose Origin isn't its own site URL, so the proxy opens
// the upstream socket itself, without an Origin header (as the phone app
// does). Flutter's own `web_dev_config.yaml` proxy can't do this: it doesn't
// forward WebSocket upgrades.
//
// Not used on phones, which talk to Mattermost directly.

import 'dart:async';
import 'dart:io';

Future<void> main(List<String> args) =>
    runZonedGuarded(() => _main(args), (e, _) => stderr.writeln('proxy: $e')) ??
    Future.value();

Future<void> _main(List<String> args) async {
  String option(String name, String fallback) {
    final i = args.indexOf('--$name');
    return i >= 0 && i + 1 < args.length ? args[i + 1] : fallback;
  }

  final port = int.parse(option('port', '8098'));
  final app = Uri.parse(option('app', 'http://localhost:8099'));
  final mattermost = Uri.parse(option('mattermost', 'http://localhost:8065'));
  final client = HttpClient()..autoUncompress = false;

  final server = await HttpServer.bind(InternetAddress.loopbackIPv4, port);
  stdout.writeln(
    'Proxy on http://localhost:$port  '
    '(/api -> $mattermost, rest -> $app)',
  );

  await for (final request in server) {
    final upstream = request.uri.path.startsWith('/api/') ? mattermost : app;
    final target = upstream.replace(
      path: request.uri.path,
      query: request.uri.hasQuery ? request.uri.query : null,
    );
    unawaited(
      (WebSocketTransformer.isUpgradeRequest(request)
              ? _socket(request, target)
              : _http(client, request, target))
          .catchError((Object e) {
            stderr.writeln('${request.method} ${request.uri}: $e');
            try {
              request.response
                ..statusCode = HttpStatus.badGateway
                ..close();
            } catch (_) {}
          }),
    );
  }
}

const _hopByHop = {
  'connection',
  'keep-alive',
  'proxy-authenticate',
  'proxy-authorization',
  'te',
  'trailer',
  'transfer-encoding',
  'upgrade',
  'host',
  'origin',
  'content-length',
};

Future<void> _http(HttpClient client, HttpRequest request, Uri target) async {
  final out = await client.openUrl(request.method, target);
  out.followRedirects = false;
  request.headers.forEach((name, values) {
    if (!_hopByHop.contains(name)) {
      for (final v in values) {
        out.headers.add(name, v);
      }
    }
  });
  await out.addStream(request);
  final upstream = await out.close();
  final response = request.response..statusCode = upstream.statusCode;
  upstream.headers.forEach((name, values) {
    if (!_hopByHop.contains(name)) {
      for (final v in values) {
        response.headers.add(name, v);
      }
    }
  });
  await response.addStream(upstream);
  await response.close();
}

Future<void> _socket(HttpRequest request, Uri target) async {
  final protocols = request.headers['sec-websocket-protocol'];
  final upstream = await WebSocket.connect(
    target.replace(scheme: target.scheme == 'https' ? 'wss' : 'ws').toString(),
    protocols: protocols?.expand((p) => p.split(',').map((s) => s.trim())),
  );
  final downstream = await WebSocketTransformer.upgrade(
    request,
    protocolSelector: upstream.protocol == null
        ? null
        : (_) => upstream.protocol!,
  );
  upstream.listen(
    downstream.add,
    onDone: () => _close(downstream, upstream),
    onError: (_) => _close(downstream, upstream),
  );
  downstream.listen(
    upstream.add,
    onDone: () => _close(upstream, downstream),
    onError: (_) => _close(upstream, downstream),
  );
}

/// Closes [socket] with the code [from] closed with, when that code may be
/// sent (1005 and 1006 are only ever reported, never sent).
void _close(WebSocket socket, WebSocket from) {
  final code = from.closeCode;
  final sendable =
      code != null &&
      (code == 1000 ||
          (code >= 1001 && code <= 1003) ||
          (code >= 1007 && code <= 1014) ||
          (code >= 3000 && code <= 4999));
  socket
      .close(sendable ? code : null, sendable ? from.closeReason : null)
      .ignore();
}
