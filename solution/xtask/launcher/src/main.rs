//! What `cargo xtask` runs. It builds xtask, copies the binary to `target/<profile>/xtask-runs/`,
//! and runs the copy with the same arguments.
//!
//! Windows can't replace an .exe while it runs, so with xtask run in place a long run (an eval)
//! made every other `cargo xtask` fail with "Access is denied" whenever xtask had changed. The
//! copy is what runs, so cargo is always free to rebuild `xtask.exe`. This launcher itself is
//! small and rarely changes; the same lock would apply to it only if it were edited mid-run.

use anyhow::{Context, Result, bail};
use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, ExitStatus};

const RUNS_DIR: &str = "xtask-runs";

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(e) => {
            eprintln!("cargo xtask: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<ExitCode> {
    let bin_dir = bin_dir()?;
    build_xtask()?;
    let runs = bin_dir.join(RUNS_DIR);
    remove_stale_copies(&runs);
    let copy = copy_xtask(&bin_dir, &runs)?;
    let status = Command::new(&copy)
        .args(env::args_os().skip(1))
        .status()
        .with_context(|| format!("running {}", copy.display()));
    let _ = fs::remove_file(&copy);
    Ok(exit_code(status?))
}

/// `target/<profile>/`, where cargo put this launcher and will put xtask.
fn bin_dir() -> Result<PathBuf> {
    let exe = env::current_exe().context("locating the launcher")?;
    Ok(exe.parent().context("the launcher has no parent directory")?.to_path_buf())
}

/// `cargo build -p xtask` with the cargo that ran us (so the same toolchain and target dir).
fn build_xtask() -> Result<()> {
    let cargo = env::var_os("CARGO").unwrap_or_else(|| OsString::from("cargo"));
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.toml");
    let status = Command::new(cargo)
        .args(["build", "--quiet", "-p", "xtask", "--manifest-path"])
        .arg(manifest)
        .status()
        .context("running cargo build -p xtask")?;
    if !status.success() {
        bail!("building xtask failed");
    }
    Ok(())
}

/// Copies left by runs that ended without cleaning up (Ctrl+C). A copy still running stays locked
/// on Windows, so the failed removal is what spares it.
fn remove_stale_copies(runs: &Path) {
    let Ok(entries) = fs::read_dir(runs) else { return };
    for entry in entries.flatten() {
        let _ = fs::remove_file(entry.path());
    }
}

fn copy_xtask(bin_dir: &Path, runs: &Path) -> Result<PathBuf> {
    let name = format!("xtask{}", env::consts::EXE_SUFFIX);
    fs::create_dir_all(runs).with_context(|| format!("creating {}", runs.display()))?;
    let copy = runs.join(format!("xtask-{}{}", std::process::id(), env::consts::EXE_SUFFIX));
    fs::copy(bin_dir.join(&name), &copy).with_context(|| format!("copying {name} to {}", copy.display()))?;
    Ok(copy)
}

fn exit_code(status: ExitStatus) -> ExitCode {
    match status.code() {
        Some(code) => ExitCode::from(u8::try_from(code).unwrap_or(1)),
        None => ExitCode::FAILURE,
    }
}
