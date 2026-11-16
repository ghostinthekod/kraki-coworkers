//! The coworker model on the host's Ollama: a model tag with a Modelfile in `ollama/`
//! (e.g. `qwen3:14b-8k` from `qwen3-14b-8k.Modelfile`) is created from it, so settings such as
//! the context window live in the repository, not in someone's Ollama (docs/tickets/P1-11).

use crate::{root, step};
use anyhow::{Context, Result, bail};
use std::path::PathBuf;
use std::process::Command;

/// The Modelfile for a model tag, if the repository has one: `name:tag` -> `name-tag.Modelfile`.
fn modelfile(model: &str) -> PathBuf {
    root().join("ollama").join(format!("{}.Modelfile", model.replace(':', "-")))
}

/// Creates (or updates) the model from its Modelfile. `ollama create` reuses the base model's
/// weights, so this only writes a manifest. Models without a Modelfile are left as they are.
pub(crate) fn ensure_model(model: &str) -> Result<()> {
    let file = modelfile(model);
    if !file.exists() {
        return Ok(());
    }
    step(&format!("Creating the Ollama model {model} from {}", file.display()));
    let status = Command::new("ollama")
        .args(["create", model, "-f"])
        .arg(&file)
        .status()
        .context("running `ollama create` (is Ollama installed and on PATH?)")?;
    if !status.success() {
        bail!("`ollama create {model}` failed; is its base model pulled? (ollama pull qwen3:14b)");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tag_maps_to_its_modelfile() {
        assert!(modelfile("qwen3:14b-8k").ends_with("ollama/qwen3-14b-8k.Modelfile"));
        assert!(modelfile("qwen3:14b-8k").exists(), "the 8k Modelfile is in the repository");
        assert!(!modelfile("qwen3:14b").exists(), "the plain model needs no Modelfile");
    }
}
