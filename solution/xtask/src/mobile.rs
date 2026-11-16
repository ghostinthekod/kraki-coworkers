//! The Flutter app in mobile/: Flutter commands run from that folder, so they work from anywhere.

use crate::root;
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

/// `flutter <args>` in mobile/, e.g. `pub get`, `analyze`, `test`, `run --dart-define=...`.
pub(crate) fn flutter(args: &[String]) -> Result<bool> {
    let status = flutter_command()?.args(args).status().context("running flutter")?;
    Ok(status.success())
}

/// The browser loop from mobile/README.md: the dev proxy on :8098 in the background and
/// `flutter run -d web-server` (:8099) in the foreground. Quitting Flutter stops the proxy.
pub(crate) fn web() -> Result<bool> {
    let mut proxy = start_proxy()?;
    println!("Open http://localhost:8098 once Flutter says the app is being served.");
    let status = flutter_command()?.args(["run", "-d", "web-server"]).status();
    stop(&mut proxy);
    Ok(status.context("running flutter")?.success())
}

fn start_proxy() -> Result<Child> {
    // Plain `dart <file>`, not `dart run`: the proxy only imports dart: libraries, so it needs no pub get.
    Command::new(dart_exe()?)
        .current_dir(mobile_dir())
        .arg(Path::new("tool").join("web_dev_proxy.dart"))
        .stdin(Stdio::null())
        .spawn()
        .context("starting the dev proxy (tool/web_dev_proxy.dart)")
}

/// Stops the child and everything it started: on Windows `dart.exe` runs the proxy in a child
/// `dartvm.exe`, which a plain kill would leave behind, holding port 8098.
fn stop(child: &mut Child) {
    if cfg!(windows) {
        let _ = Command::new("taskkill").args(["/T", "/F", "/PID", &child.id().to_string()]).stdout(Stdio::null()).stderr(Stdio::null()).status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn flutter_command() -> Result<Command> {
    let mut command = Command::new(flutter_exe()?);
    command.current_dir(mobile_dir());
    Ok(command)
}

fn mobile_dir() -> PathBuf {
    root().join("mobile")
}

/// `flutter` on PATH (`flutter.bat` on Windows).
fn flutter_exe() -> Result<PathBuf> {
    let name = if cfg!(windows) { "flutter.bat" } else { "flutter" };
    find_on_path(name).with_context(|| format!("{name} not on PATH: install the Flutter SDK and add its bin/ folder to PATH"))
}

/// The Dart SDK bundled with that Flutter: the executable itself, not the `dart.bat` wrapper,
/// so the proxy is a direct child that `stop` can reach.
fn dart_exe() -> Result<PathBuf> {
    let flutter_bin = flutter_exe()?.parent().map(Path::to_path_buf).unwrap_or_default();
    let name = if cfg!(windows) { "dart.exe" } else { "dart" };
    let dart = flutter_bin.join("cache").join("dart-sdk").join("bin").join(name);
    if !dart.exists() {
        bail!("{} not found: run `cargo xtask flutter --version` once so Flutter downloads its Dart SDK", dart.display());
    }
    Ok(dart)
}

fn find_on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|dir| dir.join(name)).find(|candidate| candidate.is_file())
}
