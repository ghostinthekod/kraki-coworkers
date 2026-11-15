//! `cargo xtask models`: downloads the guardrail classifier (ADR 0008) into `models/`, pinned to a
//! Hugging Face revision and checked against its SHA-256. Idempotent: files already there with
//! the right checksum are kept. `models/` is gitignored and mounted read-only into the agent.

use anyhow::{Context, Result, bail};
use std::io::{Read, Write};

pub struct ModelFile {
    pub path: &'static str,
    pub sha256: &'static str,
}

/// protectai/deberta-v3-base-prompt-injection-v2 (Apache-2.0, not gated). The project is archived,
/// so this pinned copy is ours (ADR 0008).
pub const INJECTION_REPO: &str = "protectai/deberta-v3-base-prompt-injection-v2";
pub const INJECTION_REVISION: &str = "90c9989b1a342275dd0d1a95aad283c04e075671";
pub const INJECTION_DIR: &str = "models/prompt-injection";
pub const INJECTION_FILES: &[ModelFile] = &[
    ModelFile { path: "onnx/model.onnx", sha256: "f0ea7f239f765aedbde7c9e163a7cb38a79c5b8853d3f76db5152172047b228c" },
    ModelFile { path: "onnx/tokenizer.json", sha256: "752fe5f0d5678ad563e1bd2ecc1ddf7a3ba7e2024d0ac1dba1a72975e26dff2f" },
    ModelFile { path: "onnx/config.json", sha256: "3093743035223c46b1497a72e939e56fa0a50afbd7bafbf7eb8aad060b8d23f8" },
    ModelFile { path: "LICENSE", sha256: "59899c6091b540582ed617e8eeaac4919dc985ccfc35459ee9752b699be5205b" },
];

fn sha256_file(path: &std::path::Path) -> Result<String> {
    use sha2::{Digest, Sha256};
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(format!("{:x}", h.finalize()))
}

pub fn download() -> Result<()> {
    let dir = crate::root().join(INJECTION_DIR);
    std::fs::create_dir_all(&dir)?;
    for file in INJECTION_FILES {
        let name = file.path.rsplit('/').next().unwrap();
        let dest = dir.join(name);
        if dest.exists() && (file.sha256.is_empty() || sha256_file(&dest)? == file.sha256) {
            println!("  {name}: already there");
            continue;
        }
        let url = format!("https://huggingface.co/{INJECTION_REPO}/resolve/{INJECTION_REVISION}/{}", file.path);
        println!("  {name}: downloading from {url}");
        let resp = ureq::get(&url).call().with_context(|| format!("downloading {url}"))?;
        let tmp = dest.with_extension("part");
        let mut out = std::fs::File::create(&tmp)?;
        let mut reader = resp.into_reader();
        let mut buf = vec![0u8; 1 << 20];
        let mut total = 0u64;
        loop {
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n])?;
            total += n as u64;
            if total % (100 << 20) < (1 << 20) && total >= 100 << 20 {
                println!("    {} MB", total >> 20);
            }
        }
        drop(out);
        if !file.sha256.is_empty() {
            let got = sha256_file(&tmp)?;
            if got != file.sha256 {
                std::fs::remove_file(&tmp).ok();
                bail!("{name}: checksum mismatch (got {got}, expected {})", file.sha256);
            }
        }
        std::fs::rename(&tmp, &dest)?;
        println!("  {name}: {} MB, ok", total >> 20);
    }
    println!("\nClassifier files are in {INJECTION_DIR}. Restart the agent to load them: cargo xtask up");
    Ok(())
}
