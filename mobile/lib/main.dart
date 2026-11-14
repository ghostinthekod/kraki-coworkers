import 'package:material_ui/material_ui.dart';

import 'api/session_store.dart';
import 'screens/chats_screen.dart';
import 'screens/login_screen.dart';
import 'state/app_state.dart';

void main() {
  final state = AppState(store: SecureSessionStore())..restore();
  runApp(FooChatApp(state: state));
}

class FooChatApp extends StatelessWidget {
  const FooChatApp({super.key, required this.state});

  final AppState state;

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      title: 'Kraki',
      debugShowCheckedModeBanner: false,
      theme: ThemeData(colorSchemeSeed: const Color(0xFF1E6FD9)),
      darkTheme: ThemeData(
        colorSchemeSeed: const Color(0xFF1E6FD9),
        brightness: Brightness.dark,
      ),
      home: ListenableBuilder(
        listenable: state,
        builder: (context, _) {
          final session = state.session;
          return switch (state.status) {
            AuthStatus.starting =>
              const Scaffold(body: Center(child: CircularProgressIndicator())),
            AuthStatus.signedIn when session != null =>
              ChatsScreen(app: state, session: session),
            _ => LoginScreen(app: state),
          };
        },
      ),
    );
  }
}
