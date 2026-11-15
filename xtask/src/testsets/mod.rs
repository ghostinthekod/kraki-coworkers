//! Test cases, test sets and comments for the eval suite (the eval viewer's Tests page and
//! `cargo xtask eval --set`).
//!
//!   evaluation/eval-harness/tests/<id>.yaml         hand-written cases, one per file
//!   evaluation/eval-harness/tests/custom/<id>.yaml  cases made in the viewer (copies or new)
//!   evaluation/eval-harness/sets/<name>.yaml        a named list of case ids; `default` is what
//!                                                   `cargo xtask eval` runs without --set
//!   evaluation/eval-harness/comments.json           comments on cases, optionally about one run
//!
//! The viewer may only write tests/custom/, sets/ and comments.json, never a hand-written case.

mod cases;
mod comments;
mod sets;

pub use cases::{TestCase, delete_test, filter_for, fingerprint, id_of, load_tests, save_test, tests_json};
pub use comments::{change_comment, comments};
pub use sets::{TestSet, load_set, save_set, sets_json};
use anyhow::Result;
use std::path::{Path, PathBuf};

pub fn harness() -> PathBuf {
    crate::root().join("evaluation").join("eval-harness")
}

pub(super) fn tests_dir() -> PathBuf {
    harness().join("tests")
}

pub(super) fn custom_dir() -> PathBuf {
    tests_dir().join("custom")
}

pub(super) fn sets_dir() -> PathBuf {
    harness().join("sets")
}

pub(super) fn comments_file() -> PathBuf {
    harness().join("comments.json")
}

pub(super) fn yaml_files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|d| d.filter_map(Result::ok).map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "yaml" || x == "yml")).collect())
        .unwrap_or_default();
    files.sort();
    files
}

pub(super) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}
