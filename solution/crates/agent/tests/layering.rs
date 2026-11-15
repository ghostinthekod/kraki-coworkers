//! The dependency rule (see `src/lib.rs`): each layer may import only the layers inside it.
//! This reads the source files and fails on any import that points outward.

use std::fs;
use std::path::{Path, PathBuf};

/// For each layer: the crate modules it must not import, and outside crates it must not use.
const RULES: &[(&str, &[&str], &[&str])] = &[
    (
        "domain",
        &[
            "ports",
            "application",
            "adapters",
            "entry",
            "observability",
            "settings",
        ],
        &[
            "tokio",
            "reqwest",
            "axum",
            "opentelemetry",
            "tracing",
            "async_nats",
            "ort",
            "tokenizers",
        ],
    ),
    (
        "ports",
        &[
            "application",
            "adapters",
            "entry",
            "observability",
            "settings",
        ],
        &[
            "reqwest",
            "axum",
            "opentelemetry",
            "async_nats",
            "ort",
            "tokenizers",
        ],
    ),
    (
        "application",
        &["adapters", "entry", "settings"],
        &[
            "reqwest",
            "axum",
            "async_nats",
            "ort",
            "tokenizers",
            "opentelemetry",
        ],
    ),
    (
        "observability",
        &["application", "adapters", "entry", "ports", "settings"],
        &[],
    ),
    ("adapters", &["application", "entry"], &[]),
];

fn rust_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir).expect("readable source dir") {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            out.extend(rust_files(&path));
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
    out
}

/// The non-test part of a file: tests may use fakes from any layer. A module's tests are either
/// inline (`#[cfg(test)] mod tests { .. }`) or a sibling `tests.rs` (`#[cfg(test)] mod tests;`).
fn production_code<'a>(file: &Path, text: &'a str) -> &'a str {
    if file.file_name().is_some_and(|n| n == "tests.rs") {
        return "";
    }
    text.find("#[cfg(test)]").map_or(text, |i| &text[..i])
}

#[test]
fn each_layer_imports_only_inward() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut broken = Vec::new();
    for (layer, crate_modules, outside_crates) in RULES {
        for file in rust_files(&src.join(layer)) {
            let text = fs::read_to_string(&file).expect("readable file");
            for (n, line) in production_code(&file, &text).lines().enumerate() {
                let line = line.trim();
                if line.starts_with("//") {
                    continue;
                }
                for m in *crate_modules {
                    if line.contains(&format!("crate::{m}::"))
                        || line.contains(&format!("crate::{m}}}"))
                        || line.contains(&format!("crate::{m};"))
                    {
                        broken.push(format!(
                            "{}:{}: {layer} imports crate::{m}",
                            file.display(),
                            n + 1
                        ));
                    }
                }
                for c in *outside_crates {
                    let uses = line.starts_with(&format!("use {c}::"))
                        || line.starts_with(&format!("use {c};"))
                        || line.contains(&format!(" {c}::"))
                        || line.contains(&format!("({c}::"));
                    if uses {
                        broken.push(format!("{}:{}: {layer} uses {c}", file.display(), n + 1));
                    }
                }
            }
        }
    }
    assert!(
        broken.is_empty(),
        "imports that break the layering:\n{}",
        broken.join("\n")
    );
}

#[test]
fn only_settings_reads_the_environment() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let readers: Vec<String> = rust_files(&src)
        .into_iter()
        .filter(|f| !f.ends_with("settings.rs"))
        .filter(|f| production_code(f, &fs::read_to_string(f).unwrap()).contains("env::var("))
        .map(|f| f.display().to_string())
        .collect();
    assert!(
        readers.is_empty(),
        "these read environment variables outside settings.rs: {readers:?}"
    );
}
